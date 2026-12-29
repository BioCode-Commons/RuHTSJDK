// Clean-room unit 07, second writing: java.util.TreeMap and TreeSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/sorted_collections.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 07.

//! The set: a map without values (R1).

use super::{JavaComparator, JavaTreeMap, Source};

/// `java.util.TreeSet`. Everything said about [`JavaTreeMap`] holds here too.
pub struct JavaTreeSet<K, C: JavaComparator<K>> {
    map: JavaTreeMap<K, (), C>,
}

fn key_of<'a, K>(entry: (&'a K, &())) -> &'a K {
    entry.0
}

impl<K, C: JavaComparator<K>> JavaTreeSet<K, C> {
    /// `new TreeSet(comparator)`, or `new TreeSet()` with the natural order as comparator.
    pub fn new(c: C) -> Self {
        JavaTreeSet {
            map: JavaTreeMap::new(c),
        }
    }

    /// `new TreeSet(Collection)` and `new TreeSet(SortedSet)`: `items` in the iteration order of
    /// the source. See [`JavaTreeMap::from_collection`] for the ordering.
    pub fn from_collection(
        items: impl ExactSizeIterator<Item = K>,
        source: Source,
        c: C,
    ) -> Result<Self, C::Error> {
        let map = JavaTreeMap::from_collection(items.map(|item| (item, ())), source, c)?;
        Ok(JavaTreeSet { map })
    }

    /// `addAll`: whether the set has grown (R4). After an error the items before the failing one
    /// are in the set.
    pub fn add_all(
        &mut self,
        items: impl ExactSizeIterator<Item = K>,
        source: Source,
    ) -> Result<bool, C::Error> {
        let before = self.len();
        self.map.put_all(items.map(|item| (item, ())), source)?;
        Ok(self.len() > before)
    }

    /// `size()`.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn comparator(&self) -> &C {
        self.map.comparator()
    }

    pub fn comparator_mut(&mut self) -> &mut C {
        self.map.comparator_mut()
    }

    /// `add`: false if an equal item is there; that one stays, and `k` is dropped (R1).
    pub fn add(&mut self, k: K) -> Result<bool, C::Error> {
        Ok(self.map.put(k, ())?.is_none())
    }

    pub fn contains(&mut self, k: &K) -> Result<bool, C::Error> {
        self.map.contains_key(k)
    }

    /// `remove`.
    pub fn remove(&mut self, k: &K) -> Result<bool, C::Error> {
        Ok(self.take(k)?.is_some())
    }

    /// `remove`, returning the item that was in the set.
    pub fn take(&mut self, k: &K) -> Result<Option<K>, C::Error> {
        Ok(self.map.remove(k)?.map(|(item, ())| item))
    }

    /// `first()`, which throws `NoSuchElementException` for `None`.
    pub fn first(&self) -> Option<&K> {
        self.map.first().map(key_of)
    }

    /// `last()`, which throws `NoSuchElementException` for `None`.
    pub fn last(&self) -> Option<&K> {
        self.map.last().map(key_of)
    }

    /// `pollFirst()`.
    pub fn poll_first(&mut self) -> Option<K> {
        self.map.poll_first().map(|(item, ())| item)
    }

    /// `pollLast()`.
    pub fn poll_last(&mut self) -> Option<K> {
        self.map.poll_last().map(|(item, ())| item)
    }

    pub fn floor(&mut self, k: &K) -> Result<Option<&K>, C::Error> {
        Ok(self.map.floor(k)?.map(key_of))
    }

    pub fn ceiling(&mut self, k: &K) -> Result<Option<&K>, C::Error> {
        Ok(self.map.ceiling(k)?.map(key_of))
    }

    pub fn lower(&mut self, k: &K) -> Result<Option<&K>, C::Error> {
        Ok(self.map.lower(k)?.map(key_of))
    }

    pub fn higher(&mut self, k: &K) -> Result<Option<&K>, C::Error> {
        Ok(self.map.higher(k)?.map(key_of))
    }

    /// `iterator()`; `rev()` for `descendingIterator()`.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.map.keys()
    }

    /// An iteration with `Iterator.remove()` after each item for which `keep` returns false (R5).
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.map.retain(|item, ()| keep(item));
    }
}
