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

//! Coordinate-keyed map with one interval tree per reference.
#![allow(non_snake_case)]

use super::{Interval, IntervalTree, IntervalTreeIterator, Locatable};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};

// IntervalTree inherits Java Object identity equality and hashCode. Native
// identity tokens are stable for each tree and independent of its contents.
static NEXT_ID: AtomicI32 = AtomicI32::new(1);

struct Sequence<V> {
    name: Option<String>,
    hash: i32,
    identity: i32,
    tree: IntervalTree<V>,
}

impl<V> Sequence<V> {
    fn bucket(&self, capacity: usize) -> usize {
        let hash = self.hash as u32;
        (hash ^ (hash >> 16)) as usize & (capacity - 1)
    }
}

/// Exact keys use only the contig and inclusive start and end. New keys
/// returned by entrySet have the default strand and no interval name.
pub struct IntervalTreeMap<V> {
    indices: HashMap<String, usize>,
    unnamed: Option<usize>,
    sequences: Vec<Sequence<V>>,
    buckets: Vec<usize>,
}

impl<V> Default for IntervalTreeMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> IntervalTreeMap<V> {
    pub fn new() -> Self {
        Self {
            indices: HashMap::new(),
            unnamed: None,
            sequences: Vec::new(),
            buckets: vec![0; 16],
        }
    }

    fn slot(&self, sequence: Option<&str>) -> Option<usize> {
        match sequence {
            Some(name) => self.indices.get(name).copied(),
            None => self.unnamed,
        }
    }

    pub fn debugGetTree<'a>(
        &self,
        sequence: impl Into<Option<&'a str>>,
    ) -> Option<&IntervalTree<V>> {
        self.slot(sequence.into())
            .map(|id| &self.sequences[id].tree)
    }

    pub(super) fn ensure_tree(&mut self, name: Option<&str>) -> &IntervalTree<V> {
        if let Some(id) = self.slot(name) {
            return &self.sequences[id].tree;
        }
        let id = self.sequences.len();
        if let Some(key) = name {
            self.indices.insert(key.to_owned(), id);
        } else {
            self.unnamed = Some(id);
        }
        let hash = name
            .unwrap_or_default()
            .encode_utf16()
            .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)));
        let sequence = Sequence {
            name: name.map(str::to_owned),
            hash,
            identity: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            tree: IntervalTree::new(),
        };
        let capacity = self.buckets.len();
        let bucket = sequence.bucket(capacity);
        self.sequences.push(sequence);
        self.buckets[bucket] += 1;
        // Java HashMap doubles at a 0.75 load or on a long collision chain
        // below its minimum treeification capacity.
        if self.sequences.len() > capacity * 3 / 4 || (capacity < 64 && self.buckets[bucket] > 8) {
            self.buckets = vec![0; 2 * capacity];
            for sequence in &self.sequences {
                self.buckets[sequence.bucket(2 * capacity)] += 1;
            }
        }
        &self.sequences[id].tree
    }

    pub fn clear(&mut self) {
        self.indices.clear();
        self.unnamed = None;
        self.sequences.clear();
        self.buckets.fill(0);
    }

    pub fn containsKey(&self, key: &Interval) -> bool {
        self.debugGetTree(key.getContig())
            .and_then(|tree| tree.find(key.getStart(), key.getEnd()))
            .is_some()
    }

    pub fn equals(&self, other: &Self) -> bool {
        std::ptr::eq(self, other) || (self.sequences.is_empty() && other.sequences.is_empty())
    }

    /// Identity hashes cannot be reproduced numerically across JVM processes.
    pub fn hashCode(&self) -> i32 {
        self.sequences
            .iter()
            .fold(0i32, |sum, s| sum.wrapping_add(s.hash ^ s.identity))
    }

    pub fn isEmpty(&self) -> bool {
        self.sequences.iter().all(|s| s.tree.size() == 0)
    }

    pub fn size(&self) -> i32 {
        self.sequences
            .iter()
            .fold(0i32, |sum, s| sum.wrapping_add(s.tree.size()))
    }

    pub fn containsOverlapping(&self, key: &dyn Locatable) -> bool {
        self.debugGetTree(key.getContig())
            .is_some_and(|tree| tree.minOverlapper(key.getStart(), key.getEnd()).is_some())
    }

    pub fn containsContained(&self, key: &dyn Locatable) -> bool {
        self.debugGetTree(key.getContig()).is_some_and(|tree| {
            tree.overlappers(key.getStart(), key.getEnd())
                .any(|node| node.getStart() >= key.getStart() && node.getEnd() <= key.getEnd())
        })
    }
}

impl<V: Clone> IntervalTreeMap<V> {
    /// Java IntervalTreeMap(Map) in the input map's encounter order.
    pub fn fromMap(entries: impl IntoIterator<Item = (Interval, V)>) -> Result<Self, String> {
        let mut map = Self::new();
        for (key, value) in entries {
            map.put(&key, value)?;
        }
        Ok(map)
    }

    pub fn put(
        &mut self,
        key: &Interval,
        value: impl Into<Option<V>>,
    ) -> Result<Option<V>, String> {
        self.ensure_tree(key.getContig())
            .put(key.getStart(), key.getEnd(), value)
    }

    pub fn get(&self, key: &Interval) -> Option<V> {
        self.debugGetTree(key.getContig())?
            .find(key.getStart(), key.getEnd())?
            .getValue()
    }

    pub fn remove(&self, key: &Interval) -> Option<V> {
        self.debugGetTree(key.getContig())?
            .remove(key.getStart(), key.getEnd())
    }

    /// Each result slot corresponds to a matching node, including a null value.
    pub fn getOverlapping(&self, key: &dyn Locatable) -> Vec<Option<V>> {
        let Some(tree) = self.debugGetTree(key.getContig()) else {
            return Vec::new();
        };
        tree.overlappers(key.getStart(), key.getEnd())
            .map(|node| node.getValue())
            .collect()
    }

    pub fn getContained(&self, key: &dyn Locatable) -> Vec<Option<V>> {
        let Some(tree) = self.debugGetTree(key.getContig()) else {
            return Vec::new();
        };
        tree.overlappers(key.getStart(), key.getEnd())
            .filter(|node| node.getStart() >= key.getStart() && node.getEnd() <= key.getEnd())
            .map(|node| node.getValue())
            .collect()
    }

    /// Visit references by Java HashMap bucket order with insertion order
    /// within ordinary chains, and intervals by start then end within each tree.
    pub fn entrySet(&self) -> IntervalTreeMapIterator<'_, V> {
        let mut order: Vec<_> = self.sequences.iter().collect();
        order.sort_by_key(|s| s.bucket(self.buckets.len()));
        let mut entries = IntervalTreeMapIterator {
            sequences: order.into_iter(),
            current: None,
        };
        entries.advance();
        entries
    }
}

/// A snapshot of an entry's value. setValue also writes through to the map.
pub struct IntervalTreeMapEntry<'a, V> {
    tree: &'a IntervalTree<V>,
    key: Interval,
    value: Option<V>,
}

impl<V: Clone> IntervalTreeMapEntry<'_, V> {
    pub fn getKey(&self) -> &Interval {
        &self.key
    }
    pub fn getValue(&self) -> Option<V> {
        self.value.clone()
    }
    pub fn setValue(&mut self, value: impl Into<Option<V>>) -> Result<Option<V>, String> {
        self.value = value.into();
        self.tree
            .put(self.key.getStart(), self.key.getEnd(), self.value.clone())
    }
}

pub struct IntervalTreeMapIterator<'a, V> {
    sequences: std::vec::IntoIter<&'a Sequence<V>>,
    current: Option<(&'a Sequence<V>, IntervalTreeIterator<'a, V>)>,
}

impl<'a, V: Clone> IntervalTreeMapIterator<'a, V> {
    fn advance(&mut self) {
        for sequence in self.sequences.by_ref() {
            let iter = sequence.tree.iterator();
            let has_next = iter.hasNext();
            self.current = Some((sequence, iter));
            if has_next {
                break;
            }
        }
    }
    pub fn hasNext(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|(_, iter)| iter.hasNext())
    }
    pub fn nextOrError(&mut self) -> Result<IntervalTreeMapEntry<'a, V>, &'static str> {
        if !self.hasNext() {
            return Err("Iterator exhausted");
        }
        let (sequence, iter) = self.current.as_mut().ok_or("Iterator exhausted")?;
        let sequence = *sequence;
        let node = iter.nextOrError()?;
        if !iter.hasNext() {
            self.advance();
        }
        Ok(IntervalTreeMapEntry {
            tree: &sequence.tree,
            key: Interval::new(sequence.name.as_deref(), node.getStart(), node.getEnd()),
            value: node.getValue(),
        })
    }
    pub fn remove(&mut self) -> Result<(), &'static str> {
        self.current
            .as_mut()
            .ok_or("Iterator.next() has not been called")?
            .1
            .remove()
    }
}

impl<'a, V: Clone> Iterator for IntervalTreeMapIterator<'a, V> {
    type Item = IntervalTreeMapEntry<'a, V>;
    fn next(&mut self) -> Option<Self::Item> {
        self.nextOrError().ok()
    }
}

impl<'a, V: Clone> IntoIterator for &'a IntervalTreeMap<V> {
    type Item = IntervalTreeMapEntry<'a, V>;
    type IntoIter = IntervalTreeMapIterator<'a, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.entrySet()
    }
}
