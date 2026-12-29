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

//! One list of values per key, in the iteration order of `java.util.HashMap`,
//! with Java-compatible list formatting and hashing.
#![allow(non_snake_case)]

use super::TupleElement;
use java_behavior::hash_map::{JavaHashMap, JavaKey};
use std::fmt;

/// `add` appends values, including duplicates. Use `Option` for nullable keys
/// or elements. `putNullable` additionally permits a missing list at a present
/// key. A subsequent `add` replaces that null list with a fresh list.
#[derive(Clone, Debug)]
pub struct ListMap<K: JavaKey, V>(JavaHashMap<K, Option<Vec<V>>>);

impl<K: JavaKey, V> ListMap<K, V> {
    pub fn new() -> Self {
        Self(JavaHashMap::new())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn size(&self) -> i32 {
        self.len().min(i32::MAX as usize) as i32
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn isEmpty(&self) -> bool {
        self.is_empty()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Append one element, creating a list when the key is absent or null.
    pub fn add(&mut self, key: K, value: V) {
        self.extend(key, [value]);
    }

    /// As in Java, a missing list enters the map by `put`.
    pub(super) fn extend(&mut self, key: K, values: impl IntoIterator<Item = V>) {
        if let Some(list) = self.get_mut(&key) {
            list.extend(values);
        } else {
            self.put(key, values.into_iter().collect());
        }
    }

    /// None for an absent key and for a null list.
    pub fn get(&self, key: &K) -> Option<&Vec<V>> {
        self.0.get(key)?.as_ref()
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut Vec<V>> {
        self.0.get_mut(key)?.as_mut()
    }

    pub fn containsKey(&self, key: &K) -> bool {
        self.0.contains_key(key)
    }

    pub fn containsValue(&self, value: Option<&[V]>) -> bool
    where
        V: PartialEq,
    {
        self.0.iter().any(|(_, list)| list.as_deref() == value)
    }

    pub fn put(&mut self, key: K, values: Vec<V>) -> Option<Vec<V>> {
        self.putNullable(key, Some(values))
    }

    pub fn insert(&mut self, key: K, values: Vec<V>) -> Option<Vec<V>> {
        self.put(key, values)
    }

    pub fn putNullable(&mut self, key: K, values: Option<Vec<V>>) -> Option<Vec<V>> {
        self.0.put(key, values).flatten()
    }

    /// A null mapping is replaced, unlike an existing empty list.
    pub fn putIfAbsent(&mut self, key: K, values: Vec<V>) -> Option<&Vec<V>> {
        if let Some(list @ None) = self.0.get_mut(&key) {
            *list = Some(values);
            return None;
        }
        self.0.put_if_absent(key, Some(values))?.as_ref()
    }

    pub fn getOrDefault<'a>(&'a self, key: &K, default: &'a Vec<V>) -> Option<&'a Vec<V>> {
        match self.0.get(key) {
            Some(list) => list.as_ref(),
            None => Some(default),
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<Vec<V>> {
        self.0.remove(key).flatten()
    }

    pub fn equals(&self, other: &Self) -> bool
    where
        V: PartialEq,
    {
        self.len() == other.len()
            && self
                .0
                .iter()
                .all(|(key, list)| other.0.get(key).is_some_and(|other| list == other))
    }

    /// The entries in Java's order. A null list is None.
    pub fn entrySet(&self) -> Vec<(&K, Option<&Vec<V>>)> {
        self.0.iter().map(|(k, v)| (k, v.as_ref())).collect()
    }

    pub fn keySet(&self) -> Vec<&K> {
        self.0.iter().map(|(k, _)| k).collect()
    }

    pub fn valuesInJavaOrder(&self) -> Vec<Option<&Vec<V>>> {
        self.0.iter().map(|(_, v)| v.as_ref()).collect()
    }
}

impl<K: JavaKey, V: TupleElement> ListMap<K, V> {
    pub fn hashCode(&self) -> i32 {
        self.0.iter().fold(0i32, |sum, (key, list)| {
            let list = list
                .iter()
                .flatten()
                .fold(i32::from(list.is_some()), |h, v| {
                    h.wrapping_mul(31).wrapping_add(v.javaHashCode())
                });
            sum.wrapping_add(key.hash_code() ^ list)
        })
    }
}

impl<K: JavaKey + TupleElement, V: TupleElement> ListMap<K, V> {
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<K: JavaKey + TupleElement, V: TupleElement> fmt::Display for ListMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (i, (key, value)) in self.0.iter().enumerate() {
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

impl<K: JavaKey, V> Default for ListMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}
