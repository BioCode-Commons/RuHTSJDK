// Clean-room unit 02: iteration order of java.util.HashMap and HashSet.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/hash_map.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 02.

//! `java.util.HashSet`: a map without values (rule S1, experiments P07, P08).

use super::map::{IllegalArgument, JavaHashMap};
use super::JavaKey;

/// Iterates as `java.util.HashSet` does after the same calls.
pub struct JavaHashSet<K: JavaKey> {
    map: JavaHashMap<K, ()>,
}

impl<K: JavaKey> JavaHashSet<K> {
    /// `HashSet()`.
    pub fn new() -> Self {
        JavaHashSet { map: JavaHashMap::new() }
    }

    /// `HashSet(int)`.
    pub fn with_initial_capacity(n: i32) -> Result<Self, IllegalArgument> {
        Ok(JavaHashSet { map: JavaHashMap::with_initial_capacity(n)? })
    }

    /// `HashSet(int, float)`.
    pub fn with_initial_capacity_and_load_factor(n: i32, f: f32) -> Result<Self, IllegalArgument> {
        Ok(JavaHashSet { map: JavaHashMap::with_initial_capacity_and_load_factor(n, f)? })
    }

    /// `HashSet(Collection)`: the elements in the iteration order of the collection, repeated ones included. The length of the
    /// iterator is the size of the collection; it decides on the number of buckets (rule S2).
    pub fn from_elements<I>(elements: I) -> Self
    where
        I: IntoIterator<Item = K>,
        I::IntoIter: ExactSizeIterator,
    {
        let elements = elements.into_iter();
        // Rule S2, P10: the quotient is rounded to single precision and cut to an integer before 1 is added
        let buckets = ((elements.len() as f32 / 0.75f32) as u64 + 1).max(16);
        let mut set = JavaHashSet { map: JavaHashMap::with_buckets(buckets) };
        set.add_all(elements);
        set
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn contains(&self, element: &K) -> bool {
        self.map.contains_key(element)
    }

    /// `add`: true if the element was not there. As in Java the element which was there first stays.
    pub fn add(&mut self, element: K) -> bool {
        self.map.put_new(element, ())
    }

    /// `addAll`: `add` for each (P07: no room is made in advance).
    pub fn add_all(&mut self, elements: impl IntoIterator<Item = K>) {
        for e in elements {
            self.add(e);
        }
    }

    pub fn remove(&mut self, element: &K) -> bool {
        self.map.remove(element).is_some()
    }

    /// `removeAll(collection)`, whose `size()` and `contains` are given beside the elements: the Javadoc of `AbstractSet`
    /// says that the smaller of the two is iterated.
    pub fn remove_all<'a>(&mut self, size: usize, elements: impl IntoIterator<Item = &'a K>, contains: impl Fn(&K) -> bool)
    where
        K: 'a,
    {
        self.map.remove_all_keys(size, elements, contains)
    }

    pub fn clear(&mut self) {
        self.map.clear()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &K> {
        self.map.iter().map(|(k, _)| k)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn into_iter(self) -> impl ExactSizeIterator<Item = K> {
        self.map.into_iter().map(|(k, _)| k)
    }

    /// Iterates in order and removes, through `Iterator.remove`, each element for which `keep` is false.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.map.retain(|k, _| keep(k))
    }

    /// See [`JavaHashMap::order_is_determined`].
    pub fn order_is_determined(&self) -> bool {
        self.map.order_is_determined()
    }
}

impl<K: JavaKey> Default for JavaHashSet<K> {
    fn default() -> Self {
        Self::new()
    }
}

/// `HashSet.clone()`: may iterate in another order than the original, as in Java.
impl<K: JavaKey + Clone> Clone for JavaHashSet<K> {
    fn clone(&self) -> Self {
        JavaHashSet { map: self.map.clone() }
    }
}

impl<K: JavaKey + core::fmt::Debug> core::fmt::Debug for JavaHashSet<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}
