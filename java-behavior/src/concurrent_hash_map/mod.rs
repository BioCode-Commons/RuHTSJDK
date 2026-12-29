// Clean-room unit 03: iteration order of java.util.concurrent.ConcurrentHashMap.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/concurrent_hash_map.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 03.

//! Sequential model of quiescent ConcurrentHashMap traversal on Temurin 17.
//! See MODEL.md, rules 1–8. For overlapping worker histories call
//! [JavaConcurrentHashMap::mark_concurrent_fill] and check
//! [JavaConcurrentHashMap::order_is_determined] before relying on traversal.
#![forbid(unsafe_code)]
use std::collections::BTreeMap;
use std::mem;

mod key;
pub use key::JavaKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IllegalArgument;

/// Rule 3 (E2, E3). The width is virtual, even at maximum capacity.
const LIMIT: usize = 1 << 30;
const END: usize = usize::MAX;

#[derive(Clone, Copy)]
struct Group {
    first: usize,
    front: bool,
}
const EMPTY: Group = Group {
    first: END,
    front: false,
};

// The choice of storage is private to this Rust implementation. No large
// allocation on construction. Very wide maps store only occupied groups.
#[derive(Default)]
struct Directory {
    dense: Vec<Group>,
    sparse: BTreeMap<usize, Group>,
}

impl Directory {
    fn for_width(width: usize) -> Self {
        if width <= 1 << 21 {
            Self {
                dense: vec![EMPTY; width],
                sparse: BTreeMap::new(),
            }
        } else {
            Self::default()
        }
    }
    fn read(&self, number: usize) -> Group {
        self.dense
            .get(number)
            .or_else(|| self.sparse.get(&number))
            .copied()
            .unwrap_or(EMPTY)
    }
    fn write(&mut self, number: usize, g: Group) {
        if let Some(slot) = self.dense.get_mut(number) {
            *slot = g;
        } else if g.first == END {
            self.sparse.remove(&number);
        } else {
            self.sparse.insert(number, g);
        }
    }
    fn occupied(&self) -> impl Iterator<Item = (usize, Group)> + '_ {
        self.dense
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, g)| g.first != END)
            .chain(self.sparse.iter().map(|(&n, &g)| (n, g)))
    }
}

// Rows are packed. Row links and group heads are either END or valid row
// indices. Growth only rewires links. Erasing a row repairs the one incoming
// link of the last row when it is moved into the gap.
struct Row<K, V> {
    key: K,
    value: V,
    folded: usize,
    next: usize,
    arrival: u64,
}

struct Search {
    group: usize,
    previous: usize,
    found: usize,
    inspected: usize,
}

pub struct JavaConcurrentHashMap<K: JavaKey, V> {
    width: usize,
    groups: Directory,
    rows: Vec<Row<K, V>>,
    arrivals: u64,
    parallel: bool,
    lost_direction: bool,
}

// Rule 2, E1/E2. The caller supplies the Java hash code as signed bits.
fn fold(code: i32) -> usize {
    let bits = code as u32;
    ((bits ^ (bits >> 16)) & 0x7fff_ffff) as usize
}

impl<K: JavaKey, V> Default for JavaConcurrentHashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: JavaKey, V> JavaConcurrentHashMap<K, V> {
    /// Rule 3, E2. Zero denotes the undecided no-argument start.
    pub fn new() -> Self {
        Self {
            width: 0,
            groups: Directory::default(),
            rows: Vec::new(),
            arrivals: 0,
            parallel: false,
            lost_direction: false,
        }
    }

    /// Rule 3, E2/E3.
    pub fn with_initial_capacity(n: i32) -> Result<Self, IllegalArgument> {
        if n < 0 {
            return Err(IllegalArgument);
        }
        let mut w = 4;
        while w < LIMIT && n as f32 >= (w / 4 * 3) as f32 {
            w *= 2;
        }
        Ok(Self {
            width: w,
            ..Self::new()
        })
    }

    /// Rules 3–4, E2/E5. Entries must come in the source map's traversal order.
    pub fn from_entries(entries: impl ExactSizeIterator<Item = (K, V)>) -> Self {
        let mut m = Self {
            width: 16,
            ..Self::new()
        };
        m.put_all(entries);
        m
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Rule 8, E8. Record that these calls represent possibly overlapping
    /// workers. Arrival order is insufficient to recover their traversal.
    /// This flag stays set for the rest of this map's lifetime.
    pub fn mark_concurrent_fill(&mut self) {
        self.parallel = true;
    }

    /// False for a marked parallel history, or after a successful removal
    /// from a front-adding group until clear (rule 8, E7 and E8).
    pub fn order_is_determined(&self) -> bool {
        !self.parallel && !self.lost_direction
    }

    fn search(&self, key: &K, folded: usize) -> Search {
        let group = folded % self.width.max(1);
        let mut found = self.groups.read(group).first;
        let mut previous = END;
        let mut inspected = 0;
        while let Some(row) = self.rows.get(found) {
            inspected += 1;
            if row.folded == folded && key.java_equals(&row.key) {
                break;
            }
            previous = found;
            found = row.next;
        }
        Search {
            group,
            previous,
            found,
            inspected,
        }
    }

    /// Rule 1, D1/E1. A lookup does not choose a starting width.
    pub fn get(&self, key: &K) -> Option<&V> {
        let hit = self.search(key, fold(key.java_hash_code())).found;
        self.rows.get(hit).map(|row| &row.value)
    }

    // Rules 4 and 6, E4/E5/E7. A long jump is a series of binary partitions.
    fn grow_to(&mut self, goal: usize) {
        if self.width >= goal {
            return;
        }
        if self.rows.is_empty() {
            self.width = goal;
            self.groups = Directory::default();
            return;
        }
        let mut sequence = Vec::new();
        while self.width < goal {
            let w = self.width;
            let mut output = Directory::for_width(w * 2);
            for (number, g) in self.groups.occupied() {
                if self.rows[g.first].next == END {
                    output.write(
                        self.rows[g.first].folded % (2 * w),
                        Group {
                            first: g.first,
                            front: false,
                        },
                    );
                    continue;
                }
                sequence.clear();
                let mut cursor = g.first;
                let mut last_side = 0;
                let mut suffix = 0;
                while let Some(row) = self.rows.get(cursor) {
                    let side = row.folded & w;
                    if side != last_side {
                        suffix = sequence.len();
                    }
                    last_side = side;
                    sequence.push(cursor);
                    cursor = row.next;
                }
                if !g.front {
                    sequence[..suffix].reverse();
                }
                let mut heads = [END; 2];
                let mut counts = [0; 2];
                for &i in sequence.iter().rev() {
                    let row = &mut self.rows[i];
                    let side = usize::from(row.folded & w != 0);
                    row.next = heads[side];
                    heads[side] = i;
                    counts[side] += 1;
                }
                for side in 0..2 {
                    if counts[side] > 0 {
                        output.write(
                            number + side * w,
                            Group {
                                first: heads[side],
                                front: g.front && counts[side] >= 7,
                            },
                        );
                    }
                }
            }
            self.groups = output;
            self.width *= 2;
        }
    }

    // Rule 7, E6. This includes sufficiently late hits.
    fn long_search(&mut self, place: &Search) {
        if place.inspected < 8 {
            return;
        }
        let mut group = self.groups.read(place.group);
        if group.front {
            return;
        }
        if self.width < 64 {
            self.grow_to(self.width * 8);
        } else {
            group.front = true;
            self.groups.write(place.group, group);
        }
    }

    // Rules 1, 3, 5 and 7 (E2, E6, E9). The returned row survives growth.
    fn edit(
        &mut self,
        key: K,
        make: impl FnOnce(&K) -> V,
        replace: bool,
    ) -> (usize, Option<V>, bool) {
        if self.width == 0 {
            self.width = 16;
        }
        let folded = fold(key.java_hash_code());
        let place = self.search(&key, folded);
        if place.found != END {
            let old = if replace {
                Some(mem::replace(&mut self.rows[place.found].value, make(&key)))
            } else {
                None
            };
            self.long_search(&place);
            return (place.found, old, false);
        }
        let value = make(&key);
        let i = self.rows.len();
        if i == 0 && self.groups.dense.is_empty() {
            self.groups = Directory::for_width(self.width);
        }
        let mut group = self.groups.read(place.group);
        let next = if group.front || place.previous == END {
            let first = group.first;
            group.first = i;
            self.groups.write(place.group, group);
            first
        } else {
            self.rows[place.previous].next = i;
            END
        };
        self.rows.push(Row {
            key,
            value,
            folded,
            next,
            arrival: self.arrivals,
        });
        self.arrivals = self.arrivals.saturating_add(1);
        self.long_search(&place);
        if self.width < LIMIT && self.rows.len() >= self.width / 4 * 3 {
            self.grow_to(self.width * 2);
        }
        (i, None, true)
    }

    pub fn put(&mut self, key: K, value: V) -> Option<V> {
        self.edit(key, |_| value, true).1
    }

    pub fn put_if_absent(&mut self, key: K, value: V) -> Option<&V> {
        let (i, _, added) = self.edit(key, |_| value, false);
        if added {
            None
        } else {
            Some(&self.rows[i].value)
        }
    }

    pub fn compute_if_absent(&mut self, key: K, f: impl FnOnce(&K) -> V) -> &mut V {
        let (i, _, _) = self.edit(key, f, false);
        &mut self.rows[i].value
    }

    /// Rule 4, E5. Supply the argument map in its actual iteration order.
    pub fn put_all(&mut self, entries: impl ExactSizeIterator<Item = (K, V)>) {
        let size = entries.len();
        let mut goal = 4;
        while goal < LIMIT && size > goal / 3 {
            goal *= 2;
        }
        self.grow_to(goal);
        for (k, v) in entries {
            self.put(k, v);
        }
    }

    /// Rule 1 and rule 5 (D1, E6). Returning None from combine deletes a hit.
    pub fn merge(
        &mut self,
        key: K,
        value: V,
        combine: impl FnOnce(&V, V) -> Option<V>,
    ) -> Option<&V> {
        let place = self.search(&key, fold(key.java_hash_code()));
        if place.found == END {
            let (i, _, _) = self.edit(key, |_| value, false);
            return Some(&self.rows[i].value);
        }
        match combine(&self.rows[place.found].value, value) {
            Some(v) => {
                self.rows[place.found].value = v;
                self.long_search(&place);
                Some(&self.rows[place.found].value)
            }
            None => {
                self.erase(&place);
                self.long_search(&place);
                None
            }
        }
    }

    fn relink(&mut self, group: usize, previous: usize, to: usize) {
        if previous == END {
            let mut g = self.groups.read(group);
            g.first = to;
            if to == END {
                g = EMPTY;
            }
            self.groups.write(group, g);
        } else {
            self.rows[previous].next = to;
        }
    }

    // Rules 5 and 8 (E6/E7). Unlink the victim before looking for the
    // incoming link of the row that will replace it in packed storage.
    fn erase(&mut self, place: &Search) -> V {
        let i = place.found;
        if self.groups.read(place.group).front {
            self.lost_direction = true;
        }
        self.relink(place.group, place.previous, self.rows[i].next);
        let last = self.rows.len() - 1;
        if i != last {
            let number = self.rows[last].folded % self.width;
            let mut cursor = self.groups.read(number).first;
            let mut prev = END;
            while cursor != last {
                prev = cursor;
                cursor = self.rows[cursor].next;
            }
            self.relink(number, prev, i);
        }
        self.rows.swap_remove(i).value
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let place = self.search(key, fold(key.java_hash_code()));
        if place.found == END {
            None
        } else {
            Some(self.erase(&place))
        }
    }

    /// Rule 5 (E2) and rule 8. Preserve effective width and parallel status.
    pub fn clear(&mut self) {
        self.groups = Directory::default();
        self.rows.clear();
        self.lost_direction = false;
        self.arrivals = 0;
    }

    // Rule 2 and rule 8 (E1/E2, E7/E8).
    fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        let mut fallback = Vec::new();
        if self.lost_direction {
            fallback.extend(0..self.rows.len());
            fallback.sort_unstable_by_key(|&i| self.rows[i].arrival);
        }
        fallback.into_iter().chain(
            self.groups
                .occupied()
                .take_while(|_| !self.lost_direction)
                .flat_map(|(_, group)| {
                    std::iter::successors(Some(group.first), |&i| {
                        let next = self.rows[i].next;
                        (next != END).then_some(next)
                    })
                }),
        )
    }

    /// Returns sequential replay order, or insertion order after an
    /// unsupported deletion. Always check order_is_determined for fidelity.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.indices()
            .map(|i| (&self.rows[i].key, &self.rows[i].value))
    }

    #[allow(clippy::should_implement_trait)]
    pub fn into_iter(self) -> impl Iterator<Item = (K, V)> {
        let order: Vec<_> = self.indices().collect();
        let mut pairs: Vec<_> = self
            .rows
            .into_iter()
            .map(|r| Some((r.key, r.value)))
            .collect();
        order.into_iter().filter_map(move |i| pairs[i].take())
    }
}
