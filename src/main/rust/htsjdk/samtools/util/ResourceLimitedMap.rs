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

//! HTSJDK 5.0.0 resource cache with least-recently-used eviction.
#![allow(non_snake_case)]

use super::ResourceLimitedMapFunctor;
use std::collections::HashMap;
use std::hash::Hash;

struct Entry<K, V> {
    key: K,
    value: V,
    previous: Option<usize>,
    next: Option<usize>,
}

/// Entries are linked in access order by their positions in a dense array.
/// This keeps lookup, removal and promotion constant time on average. Call
/// `finalizeAll` explicitly to run cleanup for entries still in the cache.
pub struct ResourceLimitedMap<K, V, F> {
    limit: usize,
    functor: F,
    indices: HashMap<K, usize>,
    entries: Vec<Entry<K, V>>,
    eldest: Option<usize>,
    newest: Option<usize>,
}

impl<K: Clone + Eq + Hash, V, F: ResourceLimitedMapFunctor<K, V>> ResourceLimitedMap<K, V, F> {
    /// Java's LinkedHashMap constructor validates its computed initial
    /// capacity. In particular, cache sizes of zero and -1 are both accepted.
    pub fn new(cache_size: i32, functor: F) -> Result<Self, String> {
        let capacity = ((cache_size as f32 / 0.75).ceil() as i32).wrapping_add(1);
        if capacity < 0 {
            return Err(format!("Illegal initial capacity: {capacity}"));
        }
        Ok(Self {
            limit: cache_size.max(0) as usize,
            functor,
            indices: HashMap::new(),
            entries: Vec::new(),
            eldest: None,
            newest: None,
        })
    }

    /// A hit promotes the entry. A miss creates the value before evicting the
    /// eldest entry. A zero-sized cache finalizes the new value and returns None.
    pub fn get(&mut self, key: K) -> Option<&mut V> {
        if let Some(&slot) = self.indices.get(&key) {
            if self.newest != Some(slot) {
                self.unlink(slot);
                self.append(slot);
            }
            return Some(&mut self.entries[slot].value);
        }

        let value = self.functor.makeValue(&key);
        let slot = self.entries.len();
        self.indices.insert(key.clone(), slot);
        self.entries.push(Entry {
            key,
            value,
            previous: None,
            next: None,
        });
        self.append(slot);
        if self.entries.len() > self.limit {
            let eldest = self.eldest?;
            let entry = &mut self.entries[eldest];
            self.functor.finalizeValue(&entry.key, &mut entry.value);
            self.remove_slot(eldest);
        }
        // Eviction can move the newly inserted element to a different slot.
        let newest = self.newest?;
        Some(&mut self.entries[newest].value)
    }

    /// Borrow the most recently accessed value without changing access order.
    pub(super) fn newest_mut(&mut self) -> Option<&mut V> {
        Some(&mut self.entries[self.newest?].value)
    }

    /// Explicit removal transfers the value without running the finalizer.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let slot = *self.indices.get(key)?;
        Some(self.remove_slot(slot))
    }

    /// Checking for presence leaves the access order unchanged.
    pub fn containsKey(&self, key: &K) -> bool {
        self.indices.contains_key(key)
    }

    /// Run cleanup in access order from oldest to newest, then clear the map.
    pub fn finalizeAll(&mut self) {
        let mut cursor = self.eldest;
        while let Some(slot) = cursor {
            let entry = &mut self.entries[slot];
            self.functor.finalizeValue(&entry.key, &mut entry.value);
            cursor = entry.next;
        }
        self.indices.clear();
        self.entries.clear();
        self.eldest = None;
        self.newest = None;
    }

    fn unlink(&mut self, slot: usize) {
        let previous = self.entries[slot].previous;
        let next = self.entries[slot].next;
        if let Some(before) = previous {
            self.entries[before].next = next;
        } else {
            self.eldest = next;
        }
        if let Some(after) = next {
            self.entries[after].previous = previous;
        } else {
            self.newest = previous;
        }
    }

    fn append(&mut self, slot: usize) {
        self.entries[slot].previous = self.newest;
        self.entries[slot].next = None;
        if let Some(before) = self.newest {
            self.entries[before].next = Some(slot);
        } else {
            self.eldest = Some(slot);
        }
        self.newest = Some(slot);
    }

    fn remove_slot(&mut self, slot: usize) -> V {
        self.unlink(slot);
        let removed = self.entries.swap_remove(slot);
        self.indices.remove(&removed.key);
        // swap_remove fills a hole with the last physical entry. Repair the
        // two neighbors and the index without changing the access order.
        if slot < self.entries.len() {
            let moved = &self.entries[slot];
            let (previous, next) = (moved.previous, moved.next);
            self.indices.insert(moved.key.clone(), slot);
            if let Some(before) = previous {
                self.entries[before].next = Some(slot);
            } else {
                self.eldest = Some(slot);
            }
            if let Some(after) = next {
                self.entries[after].previous = Some(slot);
            } else {
                self.newest = Some(slot);
            }
        }
        removed.value
    }
}
