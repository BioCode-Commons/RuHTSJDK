/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! One list of values per hash key, with Java-compatible list formatting,
//! hashing and explicit views in Java hash-bucket order.
#![allow(non_snake_case)]

use super::TupleElement;
use std::borrow::Borrow;
use std::collections::{hash_map, HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasher, Hash};
use std::ops::{Deref, DerefMut};

/// `add` appends values, including duplicates. Use `Option` for nullable keys
/// or elements. `putNullable` additionally permits a missing list at a present
/// key. A subsequent `add` replaces that null list with a fresh list.
///
/// Deref and native iteration retain the original Rust HashMap interface for
/// non-null lists. Use the map's methods when changing keys to preserve their
/// Java encounter order, and `entrySet` or `keySet` for Java traversal.
#[derive(Clone, Debug)]
pub struct ListMap<K, V> {
    values: HashMap<K, Vec<V>>,
    nulls: HashSet<K>,
    // Index encounter order by the native key hash to keep non-Clone keys
    // supported. These ranks are never used for equality or lookup.
    ranks: HashMap<u64, usize>,
    next_rank: usize,
    peak: usize,
}

impl<K, V> ListMap<K, V> {
    pub fn new() -> Self {
        Self {
            values: HashMap::new(),
            nulls: HashSet::new(),
            ranks: HashMap::new(),
            next_rank: 0,
            peak: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.values.len() + self.nulls.len()
    }

    pub fn size(&self) -> i32 {
        self.len().min(i32::MAX as usize) as i32
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.nulls.is_empty()
    }

    pub fn isEmpty(&self) -> bool {
        self.is_empty()
    }

    pub fn clear(&mut self) {
        self.values.clear();
        self.nulls.clear();
        self.ranks.clear();
        self.next_rank = 0;
        // HashMap.clear() retains its allocated bucket count.
    }
}

impl<K: Hash + Eq, V> ListMap<K, V> {
    fn record(&mut self, key: &K) {
        let id = self.values.hasher().hash_one(key);
        if let hash_map::Entry::Vacant(v) = self.ranks.entry(id) {
            v.insert(self.next_rank);
            self.next_rank += 1;
            self.peak = self.peak.max(self.ranks.len());
        }
    }

    pub(super) fn initialize(&mut self, key: K) -> &mut Vec<V> {
        self.record(&key);
        self.nulls.remove(&key);
        self.values.entry(key).or_default()
    }

    /// Append one element, creating a list when the key is absent or null.
    pub fn add(&mut self, key: K, value: V) {
        self.initialize(key).push(value);
    }

    pub fn containsKey<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.values.contains_key(key) || self.nulls.contains(key)
    }

    pub fn containsValue(&self, value: Option<&[V]>) -> bool
    where
        V: PartialEq,
    {
        match value {
            None => !self.nulls.is_empty(),
            Some(v) => self.values.values().any(|list| list.as_slice() == v),
        }
    }

    pub fn put(&mut self, key: K, values: Vec<V>) -> Option<Vec<V>> {
        self.record(&key);
        self.nulls.remove(&key);
        self.values.insert(key, values)
    }

    pub fn insert(&mut self, key: K, values: Vec<V>) -> Option<Vec<V>> {
        self.put(key, values)
    }

    pub fn putNullable(&mut self, key: K, values: Option<Vec<V>>) -> Option<Vec<V>> {
        if let Some(values) = values {
            return self.put(key, values);
        }
        self.record(&key);
        let previous = self.values.remove(&key);
        self.nulls.insert(key);
        previous
    }

    /// A null mapping is replaced, unlike an existing empty list.
    pub fn putIfAbsent(&mut self, key: K, values: Vec<V>) -> Option<&Vec<V>> {
        self.record(&key);
        self.nulls.remove(&key);
        match self.values.entry(key) {
            hash_map::Entry::Occupied(entry) => Some(entry.into_mut()),
            hash_map::Entry::Vacant(entry) => {
                entry.insert(values);
                None
            }
        }
    }

    pub fn getOrDefault<'a, Q>(&'a self, key: &Q, default: &'a Vec<V>) -> Option<&'a Vec<V>>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if self.nulls.contains(key) {
            None
        } else {
            Some(self.values.get(key).unwrap_or(default))
        }
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<Vec<V>>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.nulls.remove(key);
        self.ranks.remove(&self.values.hasher().hash_one(key));
        self.values.remove(key)
    }

    pub fn equals(&self, other: &Self) -> bool
    where
        V: PartialEq,
    {
        self.nulls == other.nulls && self.values == other.values
    }
}

impl<K: Hash + Eq + TupleElement, V> ListMap<K, V> {
    /// Snapshot in the JDK HashMap's ordinary linked-bucket iteration order.
    /// Java does not specify a stable order for hash maps. Tree bins, keys
    /// with identical native hashes, and edits through the raw HashMap API
    /// may differ from a particular JVM's traversal.
    pub fn entrySet(&self) -> Vec<(&K, Option<&Vec<V>>)> {
        let mut capacity = 16usize;
        while self.peak.max(self.len()) > capacity - capacity / 4 && capacity < (1 << 30) {
            capacity *= 2;
        }
        let mut rows = self
            .values
            .iter()
            .map(|(k, v)| (k, Some(v)))
            .chain(self.nulls.iter().map(|k| (k, None)))
            .map(|(key, value)| {
                let hash = key.javaHashCode() as u32;
                let spread = (hash ^ (hash >> 16)) as usize;
                let rank = self
                    .ranks
                    .get(&self.values.hasher().hash_one(key))
                    .copied()
                    .unwrap_or(usize::MAX);
                (spread, rank, key, value)
            })
            .collect::<Vec<_>>();
        // Before the table reaches 64 buckets the JDK resizes a long chain
        // in preference to converting it into a tree.
        if capacity < 64 && rows.len() > 8 {
            let mut bins = [0usize; 64];
            for &(hash, _, _, _) in &rows {
                bins[hash & (capacity - 1)] += 1;
            }
            if bins.iter().any(|&n| n > 8) {
                capacity *= 2;
                if capacity < 64 {
                    bins.fill(0);
                    for &(hash, _, _, _) in &rows {
                        bins[hash & (capacity - 1)] += 1;
                    }
                    if bins.iter().any(|&n| n > 9) {
                        capacity *= 2;
                    }
                }
            }
        }
        rows.sort_by_key(|&(hash, rank, _, _)| (hash & (capacity - 1), rank, hash));
        rows.into_iter().map(|(_, _, k, v)| (k, v)).collect()
    }

    pub fn keySet(&self) -> Vec<&K> {
        self.entrySet().into_iter().map(|(k, _)| k).collect()
    }

    pub fn valuesInJavaOrder(&self) -> Vec<Option<&Vec<V>>> {
        self.entrySet().into_iter().map(|(_, v)| v).collect()
    }
}

impl<K: Hash + Eq + TupleElement, V: TupleElement> ListMap<K, V> {
    pub fn hashCode(&self) -> i32 {
        let hash = self.values.iter().fold(0i32, |sum, (key, values)| {
            let list = values.iter().fold(1i32, |h, v| {
                h.wrapping_mul(31).wrapping_add(v.javaHashCode())
            });
            sum.wrapping_add(key.javaHashCode() ^ list)
        });
        self.nulls
            .iter()
            .fold(hash, |sum, k| sum.wrapping_add(k.javaHashCode()))
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<K: Hash + Eq + TupleElement, V: TupleElement> fmt::Display for ListMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (i, (key, value)) in self.entrySet().into_iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            key.fmtJava(f)?;
            f.write_str("=")?;
            if let Some(list) = value {
                f.write_str("[")?;
                for (j, item) in list.iter().enumerate() {
                    if j > 0 {
                        f.write_str(", ")?;
                    }
                    item.fmtJava(f)?;
                }
                f.write_str("]")?;
            } else {
                f.write_str("null")?;
            }
        }
        f.write_str("}")
    }
}

impl<K, V> Default for ListMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> Deref for ListMap<K, V> {
    type Target = HashMap<K, Vec<V>>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

impl<K, V> DerefMut for ListMap<K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.values
    }
}

impl<K, V> IntoIterator for ListMap<K, V> {
    type Item = (K, Vec<V>);
    type IntoIter = hash_map::IntoIter<K, Vec<V>>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.into_iter()
    }
}

impl<'a, K, V> IntoIterator for &'a ListMap<K, V> {
    type Item = (&'a K, &'a Vec<V>);
    type IntoIter = hash_map::Iter<'a, K, Vec<V>>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter()
    }
}

impl<'a, K, V> IntoIterator for &'a mut ListMap<K, V> {
    type Item = (&'a K, &'a mut Vec<V>);
    type IntoIter = hash_map::IterMut<'a, K, Vec<V>>;
    fn into_iter(self) -> Self::IntoIter {
        self.values.iter_mut()
    }
}
