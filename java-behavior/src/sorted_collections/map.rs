// Clean-room unit 07, second writing: java.util.TreeMap and TreeSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/sorted_collections.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 07.

//! The map: everything that asks the comparator.

use super::tree::{Place, Side, Tree, NOWHERE};
use super::{JavaComparator, Source};
use std::mem;

/// `java.util.TreeMap`.
///
/// Lookups take `&mut self` because a comparator may have state. An `Err` is the exception of the
/// comparator; the map is then as Java leaves it, which is unchanged except after `put_all`.
///
/// Memory of removed entries is used for later ones, and given back by `drop` only.
pub struct JavaTreeMap<K, V, C: JavaComparator<K>> {
    tree: Tree<K, V>,
    comparator: C,
}

/// Where a search from the root has ended.
enum Search {
    Hit(Place),
    /// The key would be this child of this cell.
    Miss(Place, Side),
}

impl<K, V, C: JavaComparator<K>> JavaTreeMap<K, V, C> {
    /// `new TreeMap(comparator)`, or `new TreeMap()` with the natural order as comparator.
    pub fn new(comparator: C) -> Self {
        JavaTreeMap {
            tree: Tree::new(),
            comparator,
        }
    }

    /// `new TreeMap(Map)` and `new TreeMap(SortedMap)`: `entries` in the iteration order of the source.
    ///
    /// The constructor for a `SortedMap` takes over its comparator, so its ordering is always the
    /// same; the one for a `Map` uses the natural order, whatever its argument is.
    pub fn from_collection(
        entries: impl ExactSizeIterator<Item = (K, V)>,
        source: Source,
        comparator: C,
    ) -> Result<Self, C::Error> {
        let mut map = Self::new(comparator);
        map.put_all(entries, source)?;
        Ok(map)
    }

    /// `putAll`: `entries` in the iteration order of the argument. After an error the entries
    /// before the failing one are in the map (R4).
    pub fn put_all(
        &mut self,
        entries: impl ExactSizeIterator<Item = (K, V)>,
        source: Source,
    ) -> Result<(), C::Error> {
        let same_order = Source::Sorted {
            same_ordering: true,
        };
        if source == same_order && self.is_empty() {
            self.tree.load(entries);
        } else {
            for (key, value) in entries {
                self.put(key, value)?;
            }
        }
        Ok(())
    }

    pub fn comparator(&self) -> &C {
        &self.comparator
    }

    pub fn comparator_mut(&mut self) -> &mut C {
        &mut self.comparator
    }

    /// `size()`.
    pub fn len(&self) -> usize {
        self.tree.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn clear(&mut self) {
        self.tree.clear();
    }

    /// R1: one walk down, the wanted key always the first operand, until a comparison gives zero.
    fn search(&mut self, key: &K) -> Result<Search, C::Error> {
        let mut last = (NOWHERE, Side::Left);
        let mut place = self.tree.root();
        while let Some((present, _)) = self.tree.entry(place) {
            let order = self.comparator.compare(key, present)?;
            if order == 0 {
                return Ok(Search::Hit(place));
            }
            last = (place, Side::towards(order));
            place = self.tree.child(place, last.1);
        }
        Ok(Search::Miss(last.0, last.1))
    }

    /// The cell of a key, `NOWHERE` if there is none.
    fn find(&mut self, key: &K) -> Result<Place, C::Error> {
        Ok(match self.search(key)? {
            Search::Hit(place) => place,
            Search::Miss(..) => NOWHERE,
        })
    }

    /// Adds a key where a search has missed it.
    fn insert(&mut self, at: (Place, Side), key: K, value: V) -> Result<Place, C::Error> {
        if self.is_empty() {
            // R1: only an exception of this comparison matters.
            self.comparator.compare(&key, &key)?;
        }
        Ok(self.tree.attach(at.0, at.1, (key, value)))
    }

    fn value(&self, place: Place) -> Option<&V> {
        self.tree.entry(place).map(|(_, value)| value)
    }

    /// `put`: the value that was there. A key that was there stays, the new one is dropped (R1).
    pub fn put(&mut self, key: K, value: V) -> Result<Option<V>, C::Error> {
        match self.search(&key)? {
            Search::Hit(place) => Ok(self
                .tree
                .entry_mut(place)
                .map(|(_, present)| mem::replace(present, value))),
            Search::Miss(parent, side) => {
                self.insert((parent, side), key, value)?;
                Ok(None)
            }
        }
    }

    pub fn get(&mut self, key: &K) -> Result<Option<&V>, C::Error> {
        let place = self.find(key)?;
        Ok(self.value(place))
    }

    pub fn contains_key(&mut self, key: &K) -> Result<bool, C::Error> {
        Ok(self.find(key)? != NOWHERE)
    }

    /// `remove`: the key and the value that were in the map.
    pub fn remove(&mut self, key: &K) -> Result<Option<(K, V)>, C::Error> {
        let place = self.find(key)?;
        Ok(self.tree.detach(place))
    }

    fn pair(&self, place: Place) -> Option<(&K, &V)> {
        self.tree.entry(place).map(|(key, value)| (key, value))
    }

    /// `firstEntry()`, and `firstKey()`, which throws `NoSuchElementException` for `None`.
    pub fn first(&self) -> Option<(&K, &V)> {
        self.pair(self.tree.end(Side::Left))
    }

    /// `lastEntry()`, and `lastKey()`, which throws `NoSuchElementException` for `None`.
    pub fn last(&self) -> Option<(&K, &V)> {
        self.pair(self.tree.end(Side::Right))
    }

    /// `pollFirstEntry()`.
    pub fn poll_first(&mut self) -> Option<(K, V)> {
        self.tree.detach(self.tree.end(Side::Left))
    }

    /// `pollLastEntry()`.
    pub fn poll_last(&mut self) -> Option<(K, V)> {
        self.tree.detach(self.tree.end(Side::Right))
    }

    /// R6: the entry nearest to `key` on one side of it; with `or_equal` a zero ends the search,
    /// without it the search goes on towards that side.
    fn nearest(
        &mut self,
        key: &K,
        side: Side,
        or_equal: bool,
    ) -> Result<Option<(&K, &V)>, C::Error> {
        let mut nearest = NOWHERE;
        let mut place = self.tree.root();
        while let Some((present, _)) = self.tree.entry(place) {
            let order = self.comparator.compare(key, present)?;
            if order == 0 && or_equal {
                nearest = place;
                break;
            }
            let is_on_side = match side {
                Side::Left => order > 0,
                Side::Right => order < 0,
            };
            if is_on_side {
                nearest = place;
                place = self.tree.child(place, side.other());
            } else {
                place = self.tree.child(place, side);
            }
        }
        Ok(self.pair(nearest))
    }

    /// `floorEntry`, `floorKey`.
    pub fn floor(&mut self, k: &K) -> Result<Option<(&K, &V)>, C::Error> {
        self.nearest(k, Side::Left, true)
    }

    /// `ceilingEntry`, `ceilingKey`.
    pub fn ceiling(&mut self, k: &K) -> Result<Option<(&K, &V)>, C::Error> {
        self.nearest(k, Side::Right, true)
    }

    /// `lowerEntry`, `lowerKey`.
    pub fn lower(&mut self, k: &K) -> Result<Option<(&K, &V)>, C::Error> {
        self.nearest(k, Side::Left, false)
    }

    /// `higherEntry`, `higherKey`.
    pub fn higher(&mut self, k: &K) -> Result<Option<(&K, &V)>, C::Error> {
        self.nearest(k, Side::Right, false)
    }

    /// `entrySet()`; `rev()` for the descending order.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&K, &V)> + ExactSizeIterator {
        self.tree.iter()
    }

    /// `keySet()`.
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.iter().map(|(key, _)| key)
    }

    /// `values()`.
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> {
        self.iter().map(|(_, value)| value)
    }

    /// An iteration with `Iterator.remove()` after each entry for which `keep` returns false. It
    /// removes the entry at that position without a comparison (R5).
    pub fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        let mut place = self.tree.end(Side::Left);
        while let Some((key, value)) = self.tree.entry_mut(place) {
            if keep(key, value) {
                place = self.tree.neighbour(place, Side::Right);
            } else if self.tree.is_fork(place) {
                // The next entry moves into this cell.
                self.tree.detach(place);
            } else {
                let next = self.tree.neighbour(place, Side::Right);
                self.tree.detach(place);
                place = next;
            }
        }
    }

    /// `computeIfAbsent` for a map without null values: `f` returns `None` for null. The result is
    /// the value which is in the map afterwards.
    pub fn compute_if_absent(
        &mut self,
        key: K,
        f: impl FnOnce(&K) -> Option<V>,
    ) -> Result<Option<&V>, C::Error> {
        self.compute_with_nulls(key, |_| false, f)
    }

    /// `computeIfAbsent` where `is_null` tells which of the values stand for null (R7).
    pub fn compute_with_nulls(
        &mut self,
        key: K,
        is_null: impl Fn(&V) -> bool,
        f: impl FnOnce(&K) -> Option<V>,
    ) -> Result<Option<&V>, C::Error> {
        let place = match self.search(&key)? {
            Search::Hit(place) => {
                if self.value(place).is_some_and(is_null) {
                    let Some(new) = f(&key) else { return Ok(None) };
                    self.set_value(place, new);
                }
                place
            }
            Search::Miss(parent, side) => {
                let Some(new) = f(&key) else { return Ok(None) };
                self.insert((parent, side), key, new)?
            }
        };
        Ok(self.value(place))
    }

    /// `merge` for a map without null values: `f` gets the old value and `value`, and returns
    /// `None` for null, which removes the entry. The result is the value in the map afterwards.
    pub fn merge(
        &mut self,
        key: K,
        value: V,
        f: impl FnOnce(&V, &V) -> Option<V>,
    ) -> Result<Option<&V>, C::Error> {
        self.merge_non_null(key, value, |_| false, f)
    }

    /// `merge` where `is_null` tells which of the values in the map stand for null (R7). `value`
    /// itself must not be null: Java throws a `NullPointerException` before it searches.
    pub fn merge_non_null(
        &mut self,
        key: K,
        value: V,
        is_null: impl Fn(&V) -> bool,
        f: impl FnOnce(&V, &V) -> Option<V>,
    ) -> Result<Option<&V>, C::Error> {
        let place = match self.search(&key)? {
            Search::Hit(place) => {
                let merged = match self.value(place) {
                    Some(old) if !is_null(old) => f(old, &value),
                    _ => Some(value),
                };
                let Some(new) = merged else {
                    self.tree.detach(place);
                    return Ok(None);
                };
                self.set_value(place, new);
                place
            }
            Search::Miss(parent, side) => self.insert((parent, side), key, value)?,
        };
        Ok(self.value(place))
    }

    fn set_value(&mut self, place: Place, new: V) {
        if let Some((_, value)) = self.tree.entry_mut(place) {
            *value = new;
        }
    }
}
