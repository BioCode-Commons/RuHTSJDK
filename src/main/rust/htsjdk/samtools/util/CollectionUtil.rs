/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! HTSJDK collection construction, grouping and default generation.
//! Use `TupleElement` for Java object formatting and hash codes.
#![allow(non_snake_case)]
use super::{ListMap, TupleElement};
use std::{
    fmt::{self, Write},
    hash::Hash,
    ops::{Deref, DerefMut},
};

struct Java<'a, T: ?Sized>(&'a T);
impl<T: TupleElement + ?Sized> fmt::Display for Java<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmtJava(f)
    }
}

/// Lexical comparison of the string representations of two objects.
#[derive(Clone, Copy, Debug, Default)]
pub struct ObjectToStringComparator;

impl ObjectToStringComparator {
    pub fn compare<A: TupleElement + ?Sized, B: TupleElement + ?Sized>(&self, a: &A, b: &B) -> i32 {
        Self::compareStrings(&Java(a).to_string(), &Java(b).to_string())
    }

    /// Like Java's compareToIgnoreCase, return a character difference or
    /// the difference in UTF-16 lengths. Case mapping is per code point.
    pub(crate) fn compareStrings(a: &str, b: &str) -> i32 {
        fn fold(c: char) -> char {
            let mut upper = c.to_uppercase();
            let first = upper.next().unwrap_or(c);
            // Java Character.toUpperCase never expands a character into a string.
            let upper = if upper.next().is_none() { first } else { c };
            upper.to_lowercase().next().unwrap_or(upper)
        }
        for (left, right) in a.chars().zip(b.chars()) {
            if left != right {
                let d = fold(left) as i32 - fold(right) as i32;
                if d != 0 {
                    return d;
                }
            }
        }
        (a.encode_utf16().count() as i32).wrapping_sub(b.encode_utf16().count() as i32)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CollectionUtil;
impl CollectionUtil {
    pub const OBJECT_TOSTRING_COMPARATOR: ObjectToStringComparator = ObjectToStringComparator;
    pub const fn new() -> Self {
        Self
    }
    pub fn makeList<T>(items: impl IntoIterator<Item = T>) -> Vec<T> {
        items.into_iter().collect()
    }
    pub fn makeSet<T: Hash + Eq>(items: impl IntoIterator<Item = T>) -> CollectionSet<T> {
        items.into_iter().collect()
    }
    pub fn makeCollection<T>(iterator: impl Iterator<Item = T>) -> Vec<T> {
        iterator.collect()
    }

    /// A leading empty element leaves the builder empty, so Java does not
    /// insert a separator before the following element.
    pub fn join<T: TupleElement>(items: impl IntoIterator<Item = T>, between: &str) -> String {
        let mut text = String::new();
        for item in items {
            if !text.is_empty() {
                text.push_str(between);
            }
            let _ = write!(text, "{}", Java(&item));
        }
        text
    }

    pub fn getSoleElement<T: TupleElement>(
        items: impl IntoIterator<Item = T>,
    ) -> Result<T, String> {
        let mut iter = items.into_iter();
        let Some(first) = iter.next() else {
            return Err("Expected a single element in [], but found 0.".to_owned());
        };
        let Some(second) = iter.next() else {
            return Ok(first);
        };
        let mut text = format!(
            "Expected a single element in [{}, {}",
            Java(&first),
            Java(&second)
        );
        let mut count = 2usize;
        for item in iter {
            let _ = write!(text, ", {}", Java(&item));
            count += 1;
        }
        Err(format!("{text}], but found {count}."))
    }

    pub fn partition<K: Eq + Hash, V>(
        items: impl IntoIterator<Item = V>,
        mut keyer: impl FnMut(&V) -> K,
    ) -> MultiMap<K, V> {
        let mut map = MultiMap::new();
        for value in items {
            map.add(keyer(&value), value);
        }
        map
    }

    /// Legacy Partitioner overload.
    pub fn partitionWithPartitioner<K: Eq + Hash, V>(
        items: impl IntoIterator<Item = V>,
        mut partitioner: impl Partitioner<V, K>,
    ) -> MultiMap<K, V> {
        Self::partition(items, |value| partitioner.getPartition(value))
    }
}

pub trait Partitioner<V, K> {
    fn getPartition(&mut self, value: &V) -> K;
}

impl<V, K, F: FnMut(&V) -> K> Partitioner<V, K> for F {
    fn getPartition(&mut self, value: &V) -> K {
        self(value)
    }
}

/// Mutable HashSet-like result of makeSet. Iteration follows ListMap's Java
/// key traversal, including its documented hash-bucket limitations.
#[derive(Clone, Debug)]
pub struct CollectionSet<T>(ListMap<T, ()>);
impl<T> Default for CollectionSet<T> {
    fn default() -> Self {
        Self(ListMap::new())
    }
}
impl<T: Hash + Eq> FromIterator<T> for CollectionSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut set = Self::default();
        for item in iter {
            set.add(item);
        }
        set
    }
}
impl<T: Hash + Eq> CollectionSet<T> {
    pub fn add(&mut self, item: T) -> bool {
        self.0.put(item, Vec::new()).is_none()
    }
    pub fn contains(&self, item: &T) -> bool {
        self.0.containsKey(item)
    }
    pub fn remove(&mut self, item: &T) -> bool {
        self.0.remove(item).is_some()
    }
    pub fn clear(&mut self) {
        self.0.clear()
    }
    pub fn size(&self) -> i32 {
        self.0.size()
    }
    pub fn isEmpty(&self) -> bool {
        self.0.isEmpty()
    }
    pub fn equals(&self, other: &Self) -> bool {
        self.0.equals(&other.0)
    }
}
impl<T: Hash + Eq + TupleElement> CollectionSet<T> {
    pub fn iter(&self) -> std::vec::IntoIter<&T> {
        self.0.keySet().into_iter()
    }
    pub fn hashCode(&self) -> i32 {
        self.0
            .keys()
            .fold(0i32, |h, k| h.wrapping_add(k.javaHashCode()))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl<'a, T: Hash + Eq + TupleElement> IntoIterator for &'a CollectionSet<T> {
    type Item = &'a T;
    type IntoIter = std::vec::IntoIter<&'a T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl<T: Hash + Eq + TupleElement> fmt::Display for CollectionSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[")?;
        for (i, item) in self.iter().enumerate() {
            if i != 0 {
                f.write_str(", ")?;
            }
            item.fmtJava(f)?;
        }
        f.write_str("]")
    }
}

/// Nested CollectionUtil.MultiMap. The mapped collections preserve insertion
/// order, including duplicates. An empty appendAll still creates its key.
#[derive(Clone, Debug)]
pub struct MultiMap<K, V>(ListMap<K, V>);
impl<K, V> MultiMap<K, V> {
    pub fn new() -> Self {
        Self(ListMap::new())
    }
}
impl<K, V> Default for MultiMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}
impl<K, V> Deref for MultiMap<K, V> {
    type Target = ListMap<K, V>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<K, V> DerefMut for MultiMap<K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl<K: Eq + Hash, V> MultiMap<K, V> {
    fn collection(&mut self, key: K) -> Result<&mut Vec<V>, &'static str> {
        if self.0.containsKey(&key) && self.0.get(&key).is_none() {
            return Err("NullPointerException");
        }
        Ok(self.0.initialize(key))
    }
    pub fn append(&mut self, key: K, value: V) -> Result<(), &'static str> {
        self.collection(key)?.push(value);
        Ok(())
    }
    pub fn appendAll(
        &mut self,
        key: K,
        values: impl IntoIterator<Item = V>,
    ) -> Result<(), &'static str> {
        self.collection(key)?.extend(values);
        Ok(())
    }
}

/// The nested DefaultingMap.Factory interface. Closures implement it directly.
pub trait DefaultingMapFactory<V, K> {
    fn make(&mut self, key: &K) -> V;
}
impl<V, K, F: FnMut(&K) -> V> DefaultingMapFactory<V, K> for F {
    fn make(&mut self, key: &K) -> V {
        self(key)
    }
}

enum Defaults<'a, K, V> {
    Constant(V),
    Generated {
        factory: Box<dyn DefaultingMapFactory<V, K> + 'a>,
        inject: bool,
        transient: Option<V>,
    },
}

/// A constant default is shared across misses. Factory-generated values are
/// either transient or retained under their key, as chosen at construction.
pub struct DefaultingMap<'a, K, V> {
    values: ListMap<K, V>,
    defaults: Defaults<'a, K, V>,
}

impl<'a, K: Hash + Eq, V> DefaultingMap<'a, K, V> {
    pub fn new(default: V) -> Self {
        Self {
            values: ListMap::new(),
            defaults: Defaults::Constant(default),
        }
    }

    pub fn withFactory(factory: impl DefaultingMapFactory<V, K> + 'a, inject: bool) -> Self {
        Self {
            values: ListMap::new(),
            defaults: Defaults::Generated {
                factory: Box::new(factory),
                inject,
                transient: None,
            },
        }
    }

    /// The returned reference permits in-place mutation of an injected value
    /// or the shared default. A transient value is replaced on the next miss.
    pub fn get(&mut self, key: K) -> &mut V {
        if self.values.containsKey(&key) {
            return &mut self.values.get_mut(&key).expect("present value")[0];
        }
        match &mut self.defaults {
            Defaults::Constant(value) => value,
            Defaults::Generated {
                factory,
                inject,
                transient,
            } => {
                let value = factory.make(&key);
                if *inject {
                    let stored = self.values.initialize(key);
                    stored.push(value);
                    &mut stored[0]
                } else {
                    transient.insert(value)
                }
            }
        }
    }
    pub fn put(&mut self, key: K, value: V) -> Option<V> {
        self.values
            .put(key, vec![value])
            .and_then(|mut list| list.pop())
    }
    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.values.remove(key).and_then(|mut list| list.pop())
    }
    pub fn containsKey(&self, key: &K) -> bool {
        self.values.containsKey(key)
    }
    pub fn size(&self) -> i32 {
        self.values.size()
    }
    pub fn isEmpty(&self) -> bool {
        self.values.isEmpty()
    }
    pub fn clear(&mut self) {
        self.values.clear();
    }
    pub fn keySet(&self) -> Vec<&K>
    where
        K: TupleElement,
    {
        self.values.keySet()
    }
    pub fn entrySet(&self) -> Vec<(&K, &V)>
    where
        K: TupleElement,
    {
        self.values
            .entrySet()
            .into_iter()
            .map(|(k, v)| (k, &v.expect("present value")[0]))
            .collect()
    }
}
