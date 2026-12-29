// Clean-room unit 02: iteration order of java.util.HashMap and HashSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/hash_map.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 02.

//! `java.util.HashMap`. Rule numbers refer to MODEL.md.
//!
//! Storage: the entries stand in one vector in the order of insertion, each with its hash value and the link to the next entry of
//! the same bucket; a removed entry leaves a hole, and `compact` closes the holes before the vector would have to become longer.
//! `heads` has one number per bucket. A crowded bucket has a [`Tree`] instead of a chain; then its head and the links of its
//! entries carry the mark `TREE` and the number of the tree or of the node.

use super::tree::{Place, Tree, NONE};
use super::JavaKey;
use core::cmp::Ordering;
use core::num::NonZeroU32;

/// Rule B1: buckets of the first table if nothing else is asked for, and the most keys which it takes whatever the load factor is.
const FIRST_BUCKETS: usize = 16;
const FIRST_LIMIT: i32 = 12;
const MOST_BUCKETS: usize = 1 << 30;
const DEFAULT_LOAD_FACTOR: f32 = 0.75;
/// Rule G5: growth from a table with at least this many buckets doubles the limit; otherwise it is computed anew.
const DOUBLE_LIMIT_FROM: usize = 16;
/// Rule C1: a chain with this many keys becomes crowded when `put` brings one more ..
const CROWDED_FOR_PUT: usize = 8;
/// .. rule C2: and with this many when `computeIfAbsent`, `compute` or `merge` do.
const CROWDED_FOR_COMPUTE: usize = 7;
/// Rule C3: a table with fewer buckets grows instead of forming a tree.
const TREES_FROM_BUCKETS: usize = 64;
/// Rule T4: what growth leaves of a tree is a chain up to this size.
const DISSOLVE: usize = 6;

/// Mark for the number of a tree in `heads` and of a node in `Entry::link`. `NONE` carries it, too, and has to be excluded first.
const TREE: u32 = 1 << 31;

/// The `IllegalArgumentException` of the constructors (experiment P02.F).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IllegalArgument {
    /// The capacity is negative.
    InitialCapacity(i32),
    /// The load factor is not positive or not a number.
    LoadFactor(f32),
}

impl core::fmt::Display for IllegalArgument {
    /// Java's message. (`Float.toString` of Java 17 may write some numbers with more digits than necessary; this does not.)
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            IllegalArgument::InitialCapacity(n) => write!(f, "Illegal initial capacity: {n}"),
            IllegalArgument::LoadFactor(x) => {
                f.write_str("Illegal load factor: ")?;
                let size = x.abs();
                if x.is_infinite() {
                    f.write_str(if x < 0.0 { "-Infinity" } else { "Infinity" })
                } else if x == 0.0 || x.is_nan() || (1e-3..1e7).contains(&size) {
                    write!(f, "{x:?}")
                } else {
                    let text = format!("{x:E}");
                    let (digits, exponent) = text.split_once('E').unwrap_or((&text, "0"));
                    write!(f, "{digits}{}E{exponent}", if digits.contains('.') { "" } else { ".0" })
                }
            }
        }
    }
}

impl std::error::Error for IllegalArgument {}

struct Entry<K, V> {
    /// Rule A1: h ^ (h >>> 16) for the hash code h, compared as a signed number (rule T9).
    hash: i32,
    /// Next entry of the chain or `NONE`; in a crowded bucket `TREE` and the number of the node.
    link: Link,
    key: K,
    value: V,
}

/// Any number but 2^31 - 1, stored so that `Option<Entry>` is not larger than `Entry`.
#[derive(Clone, Copy)]
struct Link(NonZeroU32);

const NEVER_A_LINK: u32 = TREE - 1;

impl Link {
    #[inline]
    fn to(n: u32) -> Self {
        Link(NonZeroU32::new(n ^ NEVER_A_LINK).unwrap_or(NonZeroU32::MIN))
    }
    #[inline]
    fn get(self) -> u32 {
        self.0.get() ^ NEVER_A_LINK
    }
}

/// Iterates as `java.util.HashMap` does after the same calls.
///
/// `Clone` is `HashMap.clone()`: as in Java, the copy may have fewer buckets and another order.
pub struct JavaHashMap<K: JavaKey, V> {
    /// One per bucket: first entry of the chain, `TREE` and the number of a tree, or `NONE`. Empty before the first table exists.
    heads: Vec<u32>,
    entries: Vec<Option<Entry<K, V>>>,
    /// Number of entries which are not holes.
    size: usize,
    trees: Vec<Tree>,
    /// Numbers of trees which are not in use.
    spare: Vec<u32>,
    /// Buckets asked for with the constructor; 0: none.
    asked: usize,
    load_factor: f32,
    /// Most keys before the table grows, a 32-bit number which may overflow (rule G5); 0 while there is no table.
    limit: i32,
    /// The chains hold their entries in rising order of their numbers.
    chains_rise: bool,
    /// Rule D1: identity hash codes have had a say.
    given_up: bool,
}

/// Rule A1: h ^ (h >>> 16) for the hash code h. Its lowest bits choose the bucket, so the upper half of the hash code has a say in small
/// tables too.
#[inline]
fn fold_halves(hash_code: i32) -> i32 {
    hash_code ^ ((hash_code as u32) >> 16) as i32
}

/// Rule B3: what a map without a table asks for when `n` entries are put into it at once.
fn capacity_for(n: usize, load_factor: f32) -> u64 {
    // P10, P17.C: quotient and sum are rounded to single precision, then cut to an integer
    (n as f32 / load_factor + 1.0f32) as u64
}

/// Rule B3: `HashMap(int)` with this capacity makes as many buckets as `HashMap(Map)` for a map of `n` entries, if it has any.
pub fn capacity_of_copy(n: usize) -> i32 {
    capacity_for(n, DEFAULT_LOAD_FACTOR).min(MOST_BUCKETS as u64) as i32
}

/// Rule T9: does `a` belong on the left of `b`? The second answer is true if only identity hash codes could tell (rule D1).
fn left_of<K: JavaKey>(ha: i32, a: &K, hb: i32, b: &K) -> (bool, bool) {
    if ha != hb {
        return (ha < hb, false);
    }
    match a.compare_to(b) {
        Some(Ordering::Less) => (true, false),
        Some(Ordering::Greater) => (false, false),
        _ => left_by_name(a, b),
    }
}

/// The last criteria of rule T9: null is on the left; then the name of the class.
fn left_by_name<K: JavaKey>(a: &K, b: &K) -> (bool, bool) {
    match (a.class_name(), b.class_name()) {
        (None, _) => (true, false),
        (_, None) => (false, false),
        (Some(x), Some(y)) => match super::key::compare_text(x, y) {
            Ordering::Less => (true, false),
            Ordering::Greater => (false, false),
            Ordering::Equal => (false, true),
        },
    }
}

/// Looks for a key below the node `n` of a tree.
fn search<K: JavaKey, V>(t: &Tree, entries: &[Option<Entry<K, V>>], mut n: u32, hash: i32, key: &K) -> Option<u32> {
    while n != NONE {
        let node = t.node(n);
        let e = entries[node.entry as usize].as_ref()?; // always there
        n = if hash != e.hash {
            if hash < e.hash { node.left } else { node.right }
        } else if key.equals(&e.key) {
            return Some(node.entry);
        } else if node.left == NONE {
            node.right
        } else if node.right == NONE {
            node.left
        } else {
            match key.compare_to(&e.key) {
                Some(Ordering::Less) => node.left,
                Some(Ordering::Greater) => node.right,
                _ => {
                    if let Some(found) = search(t, entries, node.right, hash, key) {
                        return Some(found);
                    }
                    node.left
                }
            }
        };
    }
    None
}

enum Spot {
    /// The key is there: number of its entry.
    Taken(u32),
    /// It belongs into this place of the tree; `tied` as in `left_of`.
    Free { place: Place, tied: bool },
}

/// Finds the key or the place where it goes.
fn descend<K: JavaKey, V>(t: &Tree, entries: &[Option<Entry<K, V>>], hash: i32, key: &K) -> Spot {
    let mut place = Place { parent: NONE, left: false };
    let (mut n, mut tied, mut searched) = (t.root, false, false);
    while n != NONE {
        let node = t.node(n);
        let Some(e) = &entries[node.entry as usize] else { break }; // always there
        let left = if hash != e.hash {
            hash < e.hash
        } else if key.equals(&e.key) {
            return Spot::Taken(node.entry);
        } else {
            match key.compare_to(&e.key) {
                Some(Ordering::Less) => true,
                Some(Ordering::Greater) => false,
                _ => {
                    // the comparison does not lead to an equal key: it may be on either side
                    if !searched {
                        searched = true;
                        for side in [node.left, node.right] {
                            if let Some(found) = search(t, entries, side, hash, key) {
                                return Spot::Taken(found);
                            }
                        }
                    }
                    let (left, tie) = left_by_name(key, &e.key);
                    tied |= tie;
                    left
                }
            }
        };
        place = Place { parent: n, left };
        n = if left { node.left } else { node.right };
    }
    Spot::Free { place, tied }
}

/// Links lead to entries only, unless a closure or a method of a key which was called by the map has panicked and the map was used
/// further on.
#[cold]
#[inline(never)]
fn broken() -> ! {
    panic!("JavaHashMap: used after a panic in one of its calls")
}

/// Which of the two kinds of removal, see rules R1 and R2.
#[derive(Clone, Copy, PartialEq)]
enum Removal {
    ByKey,
    ByIterator,
}

/// What `put` knows about the place of a new key.
struct Site {
    /// Link of the new entry.
    link: u32,
    /// Number of keys which its chain had before; 0 in a tree.
    chained: usize,
}

impl<K: JavaKey, V> JavaHashMap<K, V> {
    /// `HashMap()`.
    pub fn new() -> Self {
        JavaHashMap {
            heads: Vec::new(),
            entries: Vec::new(),
            size: 0,
            trees: Vec::new(),
            spare: Vec::new(),
            asked: 0,
            load_factor: DEFAULT_LOAD_FACTOR,
            limit: 0,
            chains_rise: true,
            given_up: false,
        }
    }

    /// `HashMap(int)`.
    pub fn with_initial_capacity(n: i32) -> Result<Self, IllegalArgument> {
        if n < 0 {
            return Err(IllegalArgument::InitialCapacity(n));
        }
        Ok(Self::with_buckets(n as u64))
    }

    /// `HashMap(int, float)`.
    pub fn with_initial_capacity_and_load_factor(n: i32, f: f32) -> Result<Self, IllegalArgument> {
        let mut map = Self::with_initial_capacity(n)?;
        if f.is_nan() || f <= 0.0 {
            return Err(IllegalArgument::LoadFactor(f));
        }
        map.load_factor = f;
        Ok(map)
    }

    /// Rule B2: the next power of two.
    pub(crate) fn with_buckets(n: u64) -> Self {
        let mut map = Self::new();
        map.asked = n.clamp(1, MOST_BUCKETS as u64).next_power_of_two() as usize;
        map
    }

    /// `HashMap(Map)`: `entries` in the iteration order of the source map; the length of the iterator is the size of the source.
    pub fn from_entries<I>(entries: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        I::IntoIter: ExactSizeIterator,
    {
        let mut map = Self::new();
        map.put_all(entries);
        map
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.size
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    #[inline]
    fn bucket(&self, hash: i32) -> usize {
        hash as u32 as usize & (self.heads.len() - 1)
    }

    /// The entry with this key and its number.
    #[inline]
    fn find(&self, key: &K) -> Option<(u32, &Entry<K, V>)> {
        if self.size == 0 {
            return None;
        }
        let hash = fold_halves(key.hash_code());
        let mut at = self.heads[self.bucket(hash)];
        while at < TREE {
            let e = self.entries[at as usize].as_ref()?; // always there
            if e.hash == hash && key.equals(&e.key) {
                return Some((at, e));
            }
            at = e.link.get();
        }
        if at == NONE {
            return None;
        }
        let t = &self.trees[(at ^ TREE) as usize];
        let i = search(t, &self.entries, t.root, hash, key)?;
        Some((i, self.entry(i)))
    }

    #[inline]
    fn locate(&self, key: &K) -> Option<u32> {
        self.find(key).map(|(i, _)| i)
    }

    /// The entry `i`, which is not a hole.
    #[inline]
    fn entry(&self, i: u32) -> &Entry<K, V> {
        match &self.entries[i as usize] {
            Some(e) => e,
            None => broken(),
        }
    }

    #[inline]
    fn entry_mut(&mut self, i: u32) -> &mut Entry<K, V> {
        match &mut self.entries[i as usize] {
            Some(e) => e,
            None => broken(),
        }
    }

    #[inline]
    fn link(&self, i: u32) -> u32 {
        self.entry(i).link.get()
    }

    #[inline]
    fn set_link(&mut self, i: u32, link: u32) {
        self.entry_mut(i).link = Link::to(link);
    }

    #[inline]
    pub fn get(&self, key: &K) -> Option<&V> {
        self.find(key).map(|(_, e)| &e.value)
    }

    #[inline]
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.locate(key).map(|i| &mut self.entry_mut(i).value)
    }

    #[inline]
    pub fn contains_key(&self, key: &K) -> bool {
        self.locate(key).is_some()
    }

    /// `put`: the old value, if there was one. As in Java the key which was there first stays.
    pub fn put(&mut self, key: K, value: V) -> Option<V> {
        let hash = fold_halves(key.hash_code());
        match self.find_or_append(hash, &key) {
            Err(i) => Some(core::mem::replace(&mut self.entry_mut(i).value, value)),
            Ok(site) => {
                self.finish_put(hash, key, value, site);
                None
            }
        }
    }

    /// `putIfAbsent`: the value which is there already.
    pub fn put_if_absent(&mut self, key: K, value: V) -> Option<&V> {
        let hash = fold_halves(key.hash_code());
        match self.find_or_append(hash, &key) {
            Err(i) => Some(&self.entry(i).value),
            Ok(site) => {
                self.finish_put(hash, key, value, site);
                None
            }
        }
    }

    /// `putIfAbsent` for the set: true if the key is new.
    #[inline]
    pub(crate) fn put_new(&mut self, key: K, value: V) -> bool {
        let hash = fold_halves(key.hash_code());
        match self.find_or_append(hash, &key) {
            Err(_) => false,
            Ok(site) => {
                self.finish_put(hash, key, value, site);
                true
            }
        }
    }

    /// First half of `put`: `Err(number)` if the key is there; otherwise the entry which comes next is linked into its bucket
    /// (at the end of a chain: rule O1; in a tree: rule T3).
    #[inline]
    fn find_or_append(&mut self, hash: i32, key: &K) -> Result<Site, u32> {
        if self.heads.is_empty() {
            self.first_table();
        }
        let new = self.new_number();
        let b = self.bucket(hash);
        let mut at = self.heads[b];
        if at == NONE {
            self.heads[b] = new;
            return Ok(Site { link: NONE, chained: 0 });
        }
        if at & TREE != 0 {
            return self.insert_into_tree(at ^ TREE, hash, key, new);
        }
        let mut chained = 1;
        loop {
            let e = self.entry_mut(at);
            if e.hash == hash && key.equals(&e.key) {
                return Err(at);
            }
            let next = e.link.get();
            if next == NONE {
                e.link = Link::to(new);
                return Ok(Site { link: NONE, chained });
            }
            at = next;
            chained += 1;
        }
    }

    /// Second half of `put`: stores the entry; rules C1, C3, G1 in this order.
    #[inline]
    fn finish_put(&mut self, hash: i32, key: K, value: V, site: Site) {
        self.store(Entry { hash, link: Link::to(site.link), key, value });
        if site.chained >= CROWDED_FOR_PUT {
            self.crowded(self.bucket(hash));
        }
        if self.is_overfull() {
            self.grow();
        }
    }

    /// Rule G1.
    #[inline]
    fn is_overfull(&self) -> bool {
        self.size as i64 > self.limit as i64
    }

    /// Number of the entry which comes next. May give new numbers to all others.
    #[inline]
    fn new_number(&mut self) -> u32 {
        if self.entries.len() == self.entries.capacity() {
            self.make_room();
        }
        self.entries.len() as u32
    }

    /// Closes the holes if there are many, so that the vector does not grow without need.
    #[cold]
    fn make_room(&mut self) {
        let n = self.entries.len();
        if n - self.size > n / 4 {
            self.compact();
        }
        assert!(self.entries.len() < NEVER_A_LINK as usize, "JavaHashMap: too many entries");
    }

    /// Closes the holes; the order of insertion is kept.
    fn compact(&mut self) {
        let mut new = Vec::with_capacity(self.entries.len());
        let mut n = 0u32;
        for e in &self.entries {
            new.push(n);
            n += e.is_some() as u32;
        }
        let mask = self.heads.len() - 1; // there are entries, so there is a table
        for i in 0..self.entries.len() {
            let Some(e) = &mut self.entries[i] else { continue };
            let (link, to) = (e.link.get(), new[i]);
            let head = &mut self.heads[e.hash as u32 as usize & mask];
            if link & TREE != 0 && link != NONE {
                self.trees[(*head ^ TREE) as usize].nodes[(link ^ TREE) as usize].entry = to;
            } else {
                if link != NONE {
                    e.link = Link::to(new[link as usize]);
                }
                if *head == i as u32 {
                    *head = to; // not mistaken for an old number later on: `to` is not greater than `i`
                }
            }
            self.entries.swap(i, to as usize); // the place `to` is a hole or `i` itself
        }
        self.entries.truncate(self.size);
    }

    #[inline]
    fn store(&mut self, entry: Entry<K, V>) {
        self.entries.push(Some(entry));
        self.size += 1;
    }

    #[cold]
    fn insert_into_tree(&mut self, t: u32, hash: i32, key: &K, new: u32) -> Result<Site, u32> {
        let tree = &mut self.trees[t as usize];
        match descend(tree, &self.entries, hash, key) {
            Spot::Taken(i) => Err(i),
            Spot::Free { place, tied } => {
                self.given_up |= tied;
                Ok(Site { link: TREE | tree.insert(new, place), chained: 0 })
            }
        }
    }

    /// `computeIfAbsent` with a function which does not return null.
    pub fn compute_if_absent(&mut self, key: K, f: impl FnOnce(&K) -> V) -> &mut V {
        let i = match self.locate_for_compute(&key) {
            Some(i) => i,
            None => {
                let value = f(&key);
                self.insert_in_front(key, value)
            }
        };
        &mut self.entry_mut(i).value
    }

    /// `computeIfAbsent`; the function may return null. (Java also calls it for a key whose value is null; a caller who has such
    /// values uses `V = Option<..>` and [`compute`](Self::compute).)
    pub fn try_compute_if_absent(&mut self, key: K, f: impl FnOnce(&K) -> Option<V>) -> Option<&mut V> {
        let i = match self.locate_for_compute(&key) {
            Some(i) => i,
            None => {
                let value = f(&key)?;
                self.insert_in_front(key, value)
            }
        };
        Some(&mut self.entry_mut(i).value)
    }

    /// `compute`: the function gets the old value and gives the new one, `None` to have no entry.
    /// If the function panics the map must not be used any more.
    pub fn compute(&mut self, key: K, f: impl FnOnce(&K, Option<V>) -> Option<V>) {
        match self.locate_for_compute(&key) {
            Some(i) => self.replace_with(i, |k, old| f(k, Some(old))),
            None => {
                if let Some(value) = f(&key, None) {
                    self.insert_in_front(key, value);
                }
            }
        }
    }

    /// `merge`: the function gets the old value and `value`; `None` removes the entry.
    /// If the function panics the map must not be used any more.
    pub fn merge(&mut self, key: K, value: V, f: impl FnOnce(V, V) -> Option<V>) {
        match self.locate_for_compute(&key) {
            Some(i) => self.replace_with(i, |_, old| f(old, value)),
            None => {
                self.insert_in_front(key, value);
            }
        }
    }

    /// `computeIfPresent`. If the function panics the map must not be used any more.
    pub fn compute_if_present(&mut self, key: &K, f: impl FnOnce(&K, V) -> Option<V>) {
        if let Some(i) = self.locate(key) {
            self.replace_with(i, f);
        }
    }

    /// `replace(key, value)`: the old value if the key was there.
    pub fn replace(&mut self, key: &K, value: V) -> Option<V> {
        self.get_mut(key).map(|v| core::mem::replace(v, value))
    }

    /// Rule G2: `computeIfAbsent`, `compute` and `merge` let an overfull table grow before they do anything else.
    fn locate_for_compute(&mut self, key: &K) -> Option<u32> {
        if self.heads.is_empty() {
            self.first_table();
        } else if self.is_overfull() {
            self.grow();
        }
        self.locate(key)
    }

    /// Rule O2: `computeIfAbsent`, `compute` and `merge` put a new key in front of the chain; rules C2, T3. The table does not grow
    /// afterwards even if it is overfull now. Returns the number of the entry.
    fn insert_in_front(&mut self, key: K, value: V) -> u32 {
        let hash = fold_halves(key.hash_code());
        let new = self.new_number();
        let b = self.bucket(hash);
        let head = self.heads[b];
        if head != NONE && head & TREE != 0 {
            // `Err` cannot come: the key has been looked for already
            match self.insert_into_tree(head ^ TREE, hash, &key, new) {
                Ok(site) => self.store(Entry { hash, link: Link::to(site.link), key, value }),
                Err(i) => return i,
            }
            return new;
        }
        let (mut at, mut n) = (head, 0);
        while at != NONE {
            at = self.link(at);
            n += 1;
        }
        self.heads[b] = new;
        self.chains_rise &= head == NONE;
        self.store(Entry { hash, link: Link::to(head), key, value });
        if n >= CROWDED_FOR_COMPUTE {
            self.crowded(b);
        }
        new
    }

    /// The value of an entry is passed through `f`; `None` removes the entry (rule R1).
    fn replace_with(&mut self, i: u32, f: impl FnOnce(&K, V) -> Option<V>) {
        let Some(Entry { hash, link, key, value }) = self.entries[i as usize].take() else { broken() };
        match f(&key, value) {
            Some(value) => self.entries[i as usize] = Some(Entry { hash, link, key, value }),
            None => {
                self.unlink(i, hash, link.get(), Removal::ByKey);
                self.forget_one();
            }
        }
    }

    /// `putAll(map)`: `entries` in the iteration order of the source, the length of the iterator is its size; rules B3, G3.
    pub fn put_all<I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = (K, V)>,
        I::IntoIter: ExactSizeIterator,
    {
        let entries = entries.into_iter();
        let n = entries.len();
        if n == 0 {
            return;
        }
        if self.heads.is_empty() {
            let wanted = capacity_for(n, self.load_factor);
            self.asked = self.asked.max(wanted.clamp(1, MOST_BUCKETS as u64).next_power_of_two() as usize);
        } else {
            while n as i64 > self.limit as i64 && self.heads.len() < MOST_BUCKETS {
                self.grow();
            }
        }
        let room = n.min(MOST_BUCKETS);
        if self.size == 0 {
            self.entries.reserve(room);
        }
        for (k, v) in entries {
            self.put(k, v);
        }
    }

    /// `remove(key)`: the value which it had.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let i = self.locate(key)?;
        Some(self.take(i))
    }

    /// `remove(key, value)`: removes the entry if `is_equal` says that its value is the one meant.
    pub fn remove_if(&mut self, key: &K, is_equal: impl FnOnce(&V) -> bool) -> bool {
        match self.locate(key) {
            Some(i) if is_equal(&self.entry(i).value) => {
                self.take(i);
                true
            }
            _ => false,
        }
    }

    /// `keySet().removeAll(collection)`, whose `size()` and `contains` are given beside its elements: the Javadoc of `AbstractSet`
    /// says that the smaller of the two is iterated (P16.C).
    pub fn remove_all_keys<'a>(&mut self, size: usize, keys: impl IntoIterator<Item = &'a K>, contains: impl Fn(&K) -> bool)
    where
        K: 'a,
    {
        if self.len() > size {
            for k in keys {
                self.remove(k);
            }
        } else {
            self.retain(|k, _| !contains(k));
        }
    }

    /// Removal of the entry `i` in the way of `remove(key)`.
    fn take(&mut self, i: u32) -> V {
        let Some(Entry { hash, link, value, .. }) = self.entries[i as usize].take() else { broken() };
        self.unlink(i, hash, link.get(), Removal::ByKey);
        self.forget_one();
        value
    }

    /// An entry has been taken out. If it was the last one all buckets are empty (rule R3: the table keeps its size).
    #[inline]
    fn forget_one(&mut self) {
        self.size -= 1;
        if self.size == 0 {
            self.entries.clear();
            self.chains_rise = true;
            self.given_up = false;
        }
    }

    /// Takes the entry `i`, which had this hash value and link, out of the chain or the tree of its bucket.
    fn unlink(&mut self, i: u32, hash: i32, link: u32, how: Removal) {
        let b = self.bucket(hash);
        let head = self.heads[b];
        if head & TREE == 0 {
            if head == i {
                self.heads[b] = link;
                return;
            }
            let mut at = head;
            loop {
                let e = self.entry_mut(at);
                let next = e.link.get();
                if next == i {
                    e.link = Link::to(link);
                    return;
                }
                at = next;
            }
        }
        let t = head ^ TREE;
        let tree = &mut self.trees[t as usize];
        if how == Removal::ByKey && tree.is_sparse() {
            // rule R1: the tree becomes a chain, in the order of the list
            let rest: Vec<u32> = self.take_tree(t).into_iter().filter(|&e| e != i).collect();
            self.heads[b] = self.chain(&rest);
            return;
        }
        let renamed = tree.delete(link ^ TREE);
        let empty = tree.root == NONE;
        if !empty && how == Removal::ByKey {
            tree.root_to_front();
        }
        if let Some(entry) = renamed {
            self.set_link(entry, link);
        }
        if empty {
            self.take_tree(t);
            self.heads[b] = NONE;
        }
    }

    /// `clear()`; rule R3.
    pub fn clear(&mut self) {
        if self.is_empty() {
            return;
        }
        self.entries.clear();
        self.heads.fill(NONE);
        self.trees.clear();
        self.spare.clear();
        self.size = 0;
        self.chains_rise = true;
        self.given_up = false;
    }

    /// Rules B1, B2.
    #[cold]
    fn first_table(&mut self) {
        if self.asked == 0 {
            self.heads = vec![NONE; FIRST_BUCKETS];
            self.limit = FIRST_LIMIT;
        } else {
            self.heads = vec![NONE; self.asked];
            self.limit = self.computed_limit();
        }
    }

    /// Rule G5: buckets * load factor in single precision, cut to an integer; 2^30 and more count as 2^31 - 1.
    fn computed_limit(&self) -> i32 {
        let limit = self.heads.len() as f32 * self.load_factor;
        if limit >= MOST_BUCKETS as f32 {
            i32::MAX
        } else {
            limit as i32
        }
    }

    /// A chain has become too long: rule C3 or T1.
    #[cold]
    fn crowded(&mut self, b: usize) {
        if self.heads.len() < TREES_FROM_BUCKETS {
            self.grow();
            return;
        }
        let mut members = Vec::with_capacity(CROWDED_FOR_PUT + 1);
        let mut at = self.heads[b];
        while at != NONE {
            members.push(at);
            at = self.link(at);
        }
        self.heads[b] = self.form_tree(&members);
    }

    /// Rule T1: a tree of these entries, inserted in this order; the list keeps the order, but the root goes to the front.
    /// Returns what belongs into `heads`.
    fn form_tree(&mut self, members: &[u32]) -> u32 {
        let mut tree = Tree::with_capacity(members.len() + 1);
        let mut last = NONE;
        for &i in members {
            let new = self.entry(i);
            let mut place = Place { parent: NONE, left: false };
            let mut any_tie = false;
            let mut n = tree.root;
            while n != NONE {
                let node = tree.node(n);
                let e = self.entry(node.entry);
                let (left, tied) = left_of(new.hash, &new.key, e.hash, &e.key);
                any_tie |= tied;
                place = Place { parent: n, left };
                n = if left { node.left } else { node.right };
            }
            self.given_up |= any_tie;
            last = tree.append(i, place, last);
            self.set_link(i, TREE | last);
        }
        tree.root_to_front();
        match self.spare.pop() {
            Some(t) => {
                self.trees[t as usize] = tree;
                TREE | t
            }
            None => {
                self.trees.push(tree);
                TREE | (self.trees.len() - 1) as u32
            }
        }
    }

    /// The entries of a tree in the order of its list; the tree is given up.
    fn take_tree(&mut self, t: u32) -> Vec<u32> {
        let tree = core::mem::replace(&mut self.trees[t as usize], Tree::with_capacity(0));
        self.spare.push(t);
        let mut list = Vec::with_capacity(tree.nodes.len());
        let mut n = tree.first;
        while n != NONE {
            let node = tree.node(n);
            list.push(node.entry);
            n = node.after;
        }
        list
    }

    /// Links these entries to a chain. Returns what belongs into `heads`.
    fn chain(&mut self, members: &[u32]) -> u32 {
        self.chains_rise &= members.windows(2).all(|w| w[0] < w[1]);
        let mut next = NONE;
        for &i in members.iter().rev() {
            self.set_link(i, next);
            next = i;
        }
        next
    }

    /// Rule G4: twice as many buckets; every bucket is divided into two, each half keeps the order.
    #[cold]
    fn grow(&mut self) {
        let old = self.heads.len();
        if old >= MOST_BUCKETS {
            return;
        }
        if self.chains_rise && self.trees.len() == self.spare.len() {
            // the same result with fewer jumps through memory
            self.heads = Vec::new();
            self.heads = vec![NONE; 2 * old];
            let mask = 2 * old - 1;
            for (i, e) in self.entries.iter_mut().enumerate().rev() {
                let Some(e) = e else { continue };
                let head = &mut self.heads[e.hash as u32 as usize & mask];
                e.link = Link::to(*head);
                *head = i as u32;
            }
        } else {
            self.heads.resize(2 * old, NONE);
            for b in 0..old {
                let head = self.heads[b];
                if head == NONE {
                    continue;
                }
                if head & TREE != 0 {
                    self.split_tree(b, old, head ^ TREE);
                } else {
                    self.split_chain(b, old, head);
                }
            }
        }
        // rule G5: twice the limit in 32 bits, or computed anew for small tables and where nothing is left
        self.limit = if old >= DOUBLE_LIMIT_FROM { self.limit.wrapping_mul(2) } else { 0 };
        if self.limit == 0 {
            self.limit = self.computed_limit();
        }
    }

    fn split_chain(&mut self, b: usize, old: usize, head: u32) {
        let mut ends = [NONE; 2];
        let mut heads = [NONE; 2];
        let mut at = head;
        while at != NONE {
            let &Entry { hash, link, .. } = self.entry(at);
            let half = (hash as u32 as usize & old != 0) as usize;
            if ends[half] == NONE {
                heads[half] = at;
            } else {
                self.set_link(ends[half], at);
            }
            ends[half] = at;
            at = link.get();
        }
        for end in ends {
            if end != NONE {
                self.set_link(end, NONE);
            }
        }
        self.heads[b] = heads[0];
        self.heads[b + old] = heads[1];
    }

    /// Rules T4 and T5; a tree of a single key (`Iterator.remove` can leave one) stays a tree (rule T5, experiment P18).
    fn split_tree(&mut self, b: usize, old: usize, t: u32) {
        let goes_up = |i: u32| self.entry(i).hash as u32 as usize & old != 0;
        let nodes = &self.trees[t as usize].nodes;
        let (n, high) = (nodes.len(), nodes.iter().filter(|m| goes_up(m.entry)).count());
        if (n > DISSOLVE || n == 1) && (high == 0 || high == n) {
            self.heads[b] = NONE;
            self.heads[if high == 0 { b } else { b + old }] = TREE | t;
            return;
        }
        let list = self.take_tree(t);
        let (hi, lo): (Vec<u32>, Vec<u32>) =
            list.into_iter().partition(|&i| self.entry(i).hash as u32 as usize & old != 0);
        for (bucket, half) in [(b, lo), (b + old, hi)] {
            self.heads[bucket] = if half.len() <= DISSOLVE { self.chain(&half) } else { self.form_tree(&half) };
        }
    }

    /// False if the JVM's order for this map is not a function of the calls: somewhere in a crowded bucket two keys had to be put
    /// into an order which have the same hash code and the same class but no order by `compareTo`. The JVM then uses their identity
    /// hash codes, which are different for other objects with the same content (rule D1). The map stays undetermined until it is empty.
    /// While the answer is false, the map iterates in the order of first insertion.
    pub fn order_is_determined(&self) -> bool {
        !self.given_up
    }

    fn walk(&self) -> Walk {
        if self.given_up { Walk::Insertion { next: 0 } } else { Walk::Buckets { next_bucket: 0, at: NONE, tree: NONE } }
    }

    /// Next entry of a walk (rule O3: bucket after bucket, each in the order of its chain or list).
    #[inline]
    fn step(&self, walk: &mut Walk) -> Option<u32> {
        match walk {
            Walk::Insertion { next } => {
                let i = *next + self.entries.get(*next..)?.iter().position(Option::is_some)?;
                *next = i + 1;
                Some(i as u32)
            }
            Walk::Buckets { next_bucket, at, tree } => {
                while *at == NONE {
                    let head = *self.heads.get(*next_bucket)?;
                    *next_bucket += 1;
                    if head & TREE == 0 {
                        *tree = NONE;
                        *at = head;
                    } else if head != NONE {
                        *tree = head ^ TREE;
                        *at = self.trees[*tree as usize].first;
                    }
                }
                if *tree == NONE {
                    let i = *at;
                    *at = self.link(i);
                    Some(i)
                } else {
                    let node = self.trees[*tree as usize].node(*at);
                    *at = node.after;
                    Some(node.entry)
                }
            }
        }
    }

    /// Numbers of all entries in the order of iteration.
    fn order(&self) -> Vec<u32> {
        let mut walk = self.walk();
        let mut order = Vec::with_capacity(self.len());
        while let Some(i) = self.step(&mut walk) {
            order.push(i);
        }
        order
    }

    /// Order of `entrySet()`.
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter { map: self, walk: self.walk(), left: self.len() }
    }

    /// Order of `entrySet()`; the values can be changed.
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        let order = self.order().into_iter();
        IterMut { order, entries: self.entries.iter_mut().map(Option::as_mut).collect() }
    }

    /// Order of `entrySet()`.
    #[allow(clippy::should_implement_trait)]
    pub fn into_iter(mut self) -> IntoIter<K, V> {
        if self.entries.len() > self.size {
            self.compact();
        }
        let mut order = self.order();
        // permute the entries in place, cycle by cycle; a finished place refers to itself
        for start in 0..order.len() {
            let mut at = start;
            loop {
                let from = order[at] as usize;
                order[at] = at as u32;
                if from == start || from == at {
                    break;
                }
                self.entries.swap(at, from);
                at = from;
            }
        }
        IntoIter { entries: self.entries.into_iter() }
    }

    /// Iterates in order and removes, through `Iterator.remove`, each entry for which `keep` is false (rule R2).
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        let mut walk = self.walk();
        let mut out = Vec::new();
        while let Some(i) = self.step(&mut walk) {
            let e = self.entry_mut(i);
            if !keep(&e.key, &mut e.value) {
                out.push(i);
            }
        }
        if out.len() == self.len() {
            // no key is left: nothing can be seen of the way in which they went
            self.clear();
            return;
        }
        for i in out {
            let Some(Entry { hash, link, .. }) = self.entries[i as usize].take() else { broken() };
            self.unlink(i, hash, link.get(), Removal::ByIterator);
            self.forget_one();
        }
    }
}

impl<K: JavaKey, V> Default for JavaHashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

/// `HashMap.clone()`: a new map with the same load factor which gets the entries in the order of iteration (rule B4).
impl<K: JavaKey + Clone, V: Clone> Clone for JavaHashMap<K, V> {
    fn clone(&self) -> Self {
        let mut map = Self::new();
        map.load_factor = self.load_factor;
        map.put_all(self.iter().map(|(k, v)| (k.clone(), v.clone())));
        map.given_up |= self.given_up;
        map
    }
}

impl<K: JavaKey + core::fmt::Debug, V: core::fmt::Debug> core::fmt::Debug for JavaHashMap<K, V> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

enum Walk {
    /// `at`: next entry of the chain, or node of the tree `tree`; `NONE`: go to `next_bucket`.
    Buckets { next_bucket: usize, at: u32, tree: u32 },
    Insertion { next: usize },
}

pub struct Iter<'a, K: JavaKey, V> {
    map: &'a JavaHashMap<K, V>,
    walk: Walk,
    left: usize,
}

impl<'a, K: JavaKey, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.left == 0 {
            return None; // the buckets behind the last key need not be looked at
        }
        self.left -= 1;
        let i = self.map.step(&mut self.walk)?;
        let e = self.map.entry(i);
        Some((&e.key, &e.value))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl<K: JavaKey, V> ExactSizeIterator for Iter<'_, K, V> {}

pub struct IterMut<'a, K, V> {
    order: std::vec::IntoIter<u32>,
    entries: Vec<Option<&'a mut Entry<K, V>>>,
}

impl<'a, K, V> Iterator for IterMut<'a, K, V> {
    type Item = (&'a K, &'a mut V);
    fn next(&mut self) -> Option<Self::Item> {
        let i = self.order.next()?;
        let e = self.entries[i as usize].take()?;
        Some((&e.key, &mut e.value))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.order.size_hint()
    }
}

impl<K, V> ExactSizeIterator for IterMut<'_, K, V> {}

pub struct IntoIter<K, V> {
    entries: std::vec::IntoIter<Option<Entry<K, V>>>,
}

impl<K, V> Iterator for IntoIter<K, V> {
    type Item = (K, V);
    fn next(&mut self) -> Option<Self::Item> {
        self.entries.next().flatten().map(|e| (e.key, e.value))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.entries.size_hint()
    }
}

impl<K, V> ExactSizeIterator for IntoIter<K, V> {}

impl<K: JavaKey, V> IntoIterator for JavaHashMap<K, V> {
    type Item = (K, V);
    type IntoIter = IntoIter<K, V>;
    fn into_iter(self) -> IntoIter<K, V> {
        JavaHashMap::into_iter(self)
    }
}

impl<'a, K: JavaKey, V> IntoIterator for &'a JavaHashMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;
    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{capacity_of_copy, JavaHashMap};

    #[test]
    fn capacity_of_copy_makes_the_table_of_a_copy() {
        for n in (1..3000).chain([12_287, 12_288, 12_289, 98_304, 98_305]) {
            let entries = || (0..n).map(|i| ((i as i32).wrapping_mul(0x9e37), ()));
            let copy: JavaHashMap<_, _> = JavaHashMap::from_entries(entries().collect::<Vec<_>>());
            let mut filled = JavaHashMap::with_initial_capacity(capacity_of_copy(n)).unwrap();
            filled.put_all(entries().take(1).collect::<Vec<_>>());
            assert_eq!(filled.heads.len(), copy.heads.len(), "{n} entries");
        }
    }
}
