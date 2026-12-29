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
use java_behavior::hash_map::{JavaHashMap, JavaHashSet, JavaKey};
use std::{
    fmt::{self, Write},
    ops::{Deref, DerefMut},
};

struct Java<'a, T: ?Sized>(&'a T);
impl<T: TupleElement + ?Sized> fmt::Display for Java<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmtJava(f)
    }
}

/// One step of the hash codes of Java's lists, arrays and many classes.
pub(crate) fn hash_step(hash: i32, value: i32) -> i32 {
    hash.wrapping_mul(31).wrapping_add(value)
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
    pub fn compareStrings(a: &str, b: &str) -> i32 {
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
    pub fn makeSet<T: JavaKey>(items: impl IntoIterator<Item = T>) -> CollectionSet<T> {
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

    pub fn partition<K: JavaKey, V>(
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
    pub fn partitionWithPartitioner<K: JavaKey, V>(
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

/// Mutable result of makeSet, in the iteration order of `java.util.HashSet`.
#[derive(Clone, Debug)]
pub struct CollectionSet<T: JavaKey>(JavaHashSet<T>);
impl<T: JavaKey> Default for CollectionSet<T> {
    fn default() -> Self {
        Self(JavaHashSet::new())
    }
}
impl<T: JavaKey> FromIterator<T> for CollectionSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut set = Self::default();
        for item in iter {
            set.add(item);
        }
        set
    }
}
impl<T: JavaKey> CollectionSet<T> {
    pub fn add(&mut self, item: T) -> bool {
        self.0.add(item)
    }
    pub fn contains(&self, item: &T) -> bool {
        self.0.contains(item)
    }
    pub fn remove(&mut self, item: &T) -> bool {
        self.0.remove(item)
    }
    pub fn clear(&mut self) {
        self.0.clear()
    }
    pub fn size(&self) -> i32 {
        self.0.len().min(i32::MAX as usize) as i32
    }
    pub fn isEmpty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn equals(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().all(|item| other.0.contains(item))
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &T> {
        self.0.iter()
    }
    pub fn hashCode(&self) -> i32 {
        self.iter()
            .fold(0i32, |h, item| h.wrapping_add(item.hash_code()))
    }
}
impl<T: JavaKey + TupleElement> CollectionSet<T> {
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl<'a, T: JavaKey> IntoIterator for &'a CollectionSet<T> {
    type Item = &'a T;
    type IntoIter = std::vec::IntoIter<&'a T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter().collect::<Vec<_>>().into_iter()
    }
}
impl<T: JavaKey + TupleElement> fmt::Display for CollectionSet<T> {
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
pub struct MultiMap<K: JavaKey, V>(ListMap<K, V>);
impl<K: JavaKey, V> MultiMap<K, V> {
    pub fn new() -> Self {
        Self(ListMap::new())
    }
}
impl<K: JavaKey, V> Default for MultiMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}
impl<K: JavaKey, V> Deref for MultiMap<K, V> {
    type Target = ListMap<K, V>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<K: JavaKey, V> DerefMut for MultiMap<K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl<K: JavaKey, V> MultiMap<K, V> {
    pub fn append(&mut self, key: K, value: V) -> Result<(), &'static str> {
        self.appendAll(key, [value])
    }
    pub fn appendAll(
        &mut self,
        key: K,
        values: impl IntoIterator<Item = V>,
    ) -> Result<(), &'static str> {
        if self.0.containsKey(&key) && self.0.get(&key).is_none() {
            return Err("NullPointerException");
        }
        self.0.extend(key, values);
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
pub struct DefaultingMap<'a, K: JavaKey, V> {
    values: JavaHashMap<K, V>,
    defaults: Defaults<'a, K, V>,
}

impl<'a, K: JavaKey, V> DefaultingMap<'a, K, V> {
    pub fn new(default: V) -> Self {
        Self {
            values: JavaHashMap::new(),
            defaults: Defaults::Constant(default),
        }
    }

    pub fn withFactory(factory: impl DefaultingMapFactory<V, K> + 'a, inject: bool) -> Self {
        Self {
            values: JavaHashMap::new(),
            defaults: Defaults::Generated {
                factory: Box::new(factory),
                inject,
                transient: None,
            },
        }
    }

    /// The returned reference permits in-place mutation of an injected value
    /// or the shared default. A transient value is replaced on the next miss.
    pub fn get(&mut self, key: K) -> &mut V
    where
        K: Clone,
    {
        if !self.values.contains_key(&key) {
            match &mut self.defaults {
                Defaults::Constant(value) => return value,
                Defaults::Generated {
                    factory,
                    inject,
                    transient,
                } => {
                    let value = factory.make(&key);
                    if !*inject {
                        return transient.insert(value);
                    }
                    self.values.put(key.clone(), value);
                }
            }
        }
        self.values.get_mut(&key).expect("present value")
    }
    pub fn put(&mut self, key: K, value: V) -> Option<V> {
        self.values.put(key, value)
    }
    pub fn remove(&mut self, key: &K) -> Option<V> {
        self.values.remove(key)
    }
    pub fn containsKey(&self, key: &K) -> bool {
        self.values.contains_key(key)
    }
    pub fn size(&self) -> i32 {
        self.values.len().min(i32::MAX as usize) as i32
    }
    pub fn isEmpty(&self) -> bool {
        self.values.is_empty()
    }
    pub fn clear(&mut self) {
        self.values.clear();
    }
    pub fn keySet(&self) -> Vec<&K> {
        self.values.iter().map(|(k, _)| k).collect()
    }
    pub fn entrySet(&self) -> Vec<(&K, &V)> {
        self.values.iter().collect()
    }
}
