/*
 * The MIT License
 *
 * Copyright (c) 2015 Tim Fennell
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

//! Sample one decision per read name in batches of novel templates.
//! Reproduce the traversal order of a Java String HashSet before applying
//! Collections.shuffle, since both affect which templates a seed selects.
#![allow(non_snake_case)]

use super::{
    downsampling_iterator::{unsupported_remove, Counts},
    util::{CloseableIterator, IteratorError, TupleElement},
    ConstantMemoryDownsamplingIterator, DownsamplingIterator, SAMRecord,
};
use std::{borrow::Borrow, collections::HashMap, vec::IntoIter};

enum Input<I: Iterator> {
    Direct(I),
    Chained(ConstantMemoryDownsamplingIterator<I>),
}

pub struct HighAccuracyDownsamplingIterator<I: Iterator> {
    source: Input<I>,
    random: Shuffle,
    counts: Counts,
    target_accuracy: f64,
    total_templates: i64,
    kept_templates: i64,
    decisions: Decisions,
    buffered: IntoIter<I::Item>,
    ready: Option<Result<I::Item, &'static str>>,
}

impl<I> HighAccuracyDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    pub fn new(source: I, proportion: f64, seed: i32) -> Result<Self, &'static str> {
        Self::from_input(Input::Direct(source), proportion, seed)
    }
    pub(super) fn chained(
        source: ConstantMemoryDownsamplingIterator<I>,
        proportion: f64,
        seed: i32,
    ) -> Result<Self, &'static str> {
        let discarded = source.getDiscardedCount();
        let mut cursor = Self::from_input(Input::Chained(source), proportion, seed)?;
        cursor.counts.recordDiscardRecords(discarded);
        Ok(cursor)
    }
    fn from_input(source: Input<I>, proportion: f64, seed: i32) -> Result<Self, &'static str> {
        Ok(Self {
            source,
            random: Shuffle::new(seed),
            counts: Counts::new(proportion)?,
            target_accuracy: 0.0001,
            total_templates: 0,
            kept_templates: 0,
            decisions: Decisions::default(),
            buffered: Vec::new().into_iter(),
            ready: None,
        })
    }
    pub fn setTargetAccuracy(&mut self, accuracy: f64) -> Result<&mut Self, &'static str> {
        if accuracy >= 1.0 || accuracy <= 1.0 / f64::from(i32::MAX) {
            return Err("Illegal value. Must be 1/MAX_INT < accuracy < 1");
        }
        self.target_accuracy = accuracy;
        Ok(self)
    }

    fn calculateTemplatesToKeep(&self, templates: i32, proportion: f64) -> i32 {
        let raw = f64::from(templates) * proportion;
        if self.kept_templates as f64 / (self.total_templates as f64) < proportion {
            raw.ceil() as i32
        } else {
            raw.floor() as i32
        }
    }

    fn bufferNextChunkOfRecords(&mut self) -> Result<bool, &'static str> {
        let limit = (1.0 / self.target_accuracy).ceil() as i32;
        let mut records: Vec<I::Item> = Vec::new();
        let mut new_names: Vec<usize> = Vec::new();
        if let Input::Chained(first) = &mut self.source {
            first.resetStatistics();
        }
        while new_names.len() < (limit as usize) {
            let next = match &mut self.source {
                Input::Direct(input) => input.next(),
                Input::Chained(input) => match input.next().transpose() {
                    Ok(item) => item,
                    Err(error) => {
                        // Java keeps novel names local until the chunk is complete.
                        // A retry must not inherit rejections from an aborted chunk.
                        for index in new_names {
                            self.decisions.unregister(
                                Borrow::<SAMRecord>::borrow(&records[index]).getReadName(),
                            );
                        }
                        return Err(error);
                    }
                },
            };
            let Some(item) = next else { break };
            let name = Borrow::<SAMRecord>::borrow(&item).getReadName();
            if self.decisions.register(name) {
                new_names.push(records.len());
            }
            records.push(item);
        }
        let mut proportion = self.counts.target;
        let mut discarded = 0;
        if let Input::Chained(first) = &self.source {
            proportion = (proportion / first.getAcceptedFraction()).clamp(0.0, 1.0);
            discarded = first.getDiscardedCount();
        }
        let templates = new_names.len() as i32;
        let keep = self.calculateTemplatesToKeep(templates, proportion);
        self.counts.recordDiscardRecords(discarded);

        let names: Vec<_> = new_names
            .iter()
            .map(|&index| Borrow::<SAMRecord>::borrow(&records[index]).getReadName())
            .collect();
        let mut order = traversal_order(&names);
        self.random.shuffle(&mut order);
        for &index in &order[(templates - keep) as usize..] {
            self.decisions.keep(names[index]);
        }
        self.total_templates = self.total_templates.wrapping_add(i64::from(templates));
        self.kept_templates = self.kept_templates.wrapping_add(i64::from(keep));
        self.buffered = records.into_iter();
        Ok(!self.buffered.as_slice().is_empty())
    }

    fn advance(&mut self) -> Result<Option<I::Item>, &'static str> {
        loop {
            if let Some(item) = self.buffered.next() {
                if self
                    .decisions
                    .accepts(Borrow::<SAMRecord>::borrow(&item).getReadName())
                {
                    self.counts.recordAcceptedRecord();
                    return Ok(Some(item));
                }
                self.counts.recordDiscardedRecord();
            } else if !self.bufferNextChunkOfRecords()? {
                return Ok(None);
            }
        }
    }
}

impl<I> Iterator for HighAccuracyDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    type Item = Result<I::Item, &'static str>;
    fn next(&mut self) -> Option<Self::Item> {
        if !self.hasNext() {
            return None;
        }
        self.nextRecord().transpose()
    }
}
impl<I> CloseableIterator for HighAccuracyDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    fn hasNext(&mut self) -> bool {
        if self.ready.is_none() {
            self.ready = self.advance().transpose();
        }
        self.ready.is_some()
    }
    fn close(&mut self) {}
    fn remove(&mut self) -> Result<(), IteratorError> {
        unsupported_remove()
    }
}
impl<I> DownsamplingIterator for HighAccuracyDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    type Record = I::Item;
    /// HTSJDK requires an initial hasNext() to populate the first record.
    fn nextRecord(&mut self) -> Result<Option<Self::Record>, &'static str> {
        let item = self
            .ready
            .take()
            .ok_or("Call to next() when hasNext() == false")??;
        self.ready = self.advance()?.map(Ok);
        Ok(Some(item))
    }
    fn getSeenCount(&self) -> i64 {
        self.counts.seen
    }
    fn getAcceptedCount(&self) -> i64 {
        self.counts.accepted
    }
    fn resetStatistics(&mut self) {
        self.counts.resetStatistics();
    }
    fn getTargetProportion(&self) -> f64 {
        self.counts.target
    }
    fn isHigherAccuracy(&self) -> bool {
        true
    }
}

// Newly seen names start as discarded. All decisions for one batch can be
// stored together because no following batch begins until this one drains.
#[derive(Default)]
struct Decisions {
    by_name: HashMap<String, bool>,
    no_name: Option<bool>,
}
impl Decisions {
    fn register(&mut self, name: Option<&str>) -> bool {
        if let Some(key) = name {
            if self.by_name.contains_key(key) {
                return false;
            }
            self.by_name.insert(key.to_owned(), false);
            true
        } else if self.no_name.is_none() {
            self.no_name = Some(false);
            true
        } else {
            false
        }
    }
    fn unregister(&mut self, name: Option<&str>) {
        if let Some(key) = name {
            self.by_name.remove(key);
        } else {
            self.no_name = None;
        }
    }
    fn keep(&mut self, name: Option<&str>) {
        if let Some(key) = name {
            if let Some(accepted) = self.by_name.get_mut(key) {
                *accepted = true;
            }
        } else {
            self.no_name = Some(true);
        }
    }
    fn accepts(&self, name: Option<&str>) -> bool {
        match name {
            Some(key) => self.by_name.get(key).copied(),
            None => self.no_name,
        }
        .unwrap_or(false)
    }
}

// java.util.Random has a 48-bit state. Its bounded integer generator rejects
// the incomplete final range, which also affects all later shuffle draws.
struct Shuffle(u64);
impl Shuffle {
    const A: u64 = 0x5deece66d;
    const MASK: u64 = (1_u64 << 48) - 1;
    fn new(seed: i32) -> Self {
        Self((seed as u64 ^ Self::A) & Self::MASK)
    }
    fn below(&mut self, bound: usize) -> usize {
        loop {
            self.0 = self.0.wrapping_mul(Self::A).wrapping_add(11) & Self::MASK;
            let bits = (self.0 >> 17) as usize;
            if bound.is_power_of_two() {
                return ((bound as u64 * bits as u64) >> 31) as usize;
            }
            let value = bits % bound;
            if bits - value + bound <= 1_usize << 31 {
                return value;
            }
        }
    }
    fn shuffle(&mut self, values: &mut [usize]) {
        for end in (2..=values.len()).rev() {
            values.swap(end - 1, self.below(end));
        }
    }
}

// HashSet uses HashMap.put, which appends to collision chains, grows after
// the load exceeds 3/4, and may grow earlier on a ninth colliding key.
// Other insertion-ordered sets of distinct Java Comparable keys can
// reuse the same bin walk. Ties compare keys only when hashes coincide.
pub(crate) trait JavaTraversalKey: Copy {
    fn key_hash(self) -> i32;
    fn greater(self, other: Self) -> bool;
}
impl JavaTraversalKey for Option<&str> {
    fn key_hash(self) -> i32 {
        self.javaHashCode()
    }
    fn greater(self, other: Self) -> bool {
        match (self, other) {
            (Some(a), Some(b)) => a.encode_utf16().cmp(b.encode_utf16()).is_gt(),
            (Some(_), None) => true,
            _ => false,
        }
    }
}
struct Entry<K> {
    key: K,
    hash: i32,
}
impl<K: JavaTraversalKey> Entry<K> {
    fn greater(&self, other: &Self) -> bool {
        if self.hash != other.hash {
            return self.hash > other.hash;
        }
        self.key.greater(other.key)
    }
}
pub(crate) fn traversal_order(keys: &[Option<&str>]) -> Vec<usize> {
    java_hash_order(keys)
}
pub(crate) fn java_hash_order<K: JavaTraversalKey>(keys: &[K]) -> Vec<usize> {
    if keys.len() <= 1 {
        return (0..keys.len()).collect();
    }
    let entries: Vec<_> = keys
        .iter()
        .map(|&key| {
            let h = key.key_hash();
            Entry {
                key,
                hash: h ^ ((h as u32 >> 16) as i32),
            }
        })
        .collect();
    let mut bins = empty_bins(16);
    for (i, name) in entries.iter().enumerate() {
        let capacity = bins.len();
        let bin = &mut bins[name.hash as usize & (capacity - 1)];
        if let Some(tree) = &mut bin.tree {
            let parent = tree.insert(i, &entries);
            let pos = bin
                .order
                .iter()
                .position(|&x| x == parent)
                .expect("tree parent");
            bin.order.insert(pos + 1, i);
            bin.promote_root();
        } else {
            bin.order.push(i);
            if bin.order.len() > 8 {
                if capacity < 64 {
                    bins = split_bins(bins, &entries);
                } else {
                    bin.treeify(&entries);
                }
            }
        }
        if i >= bins.len() / 4 * 3 && bins.len() < 1 << 30 {
            bins = split_bins(bins, &entries);
        }
    }
    bins.into_iter().flat_map(|bin| bin.order).collect()
}

fn empty_bins(n: usize) -> Vec<Bin> {
    std::iter::repeat_with(Bin::default).take(n).collect()
}

fn split_bins<K: JavaTraversalKey>(old: Vec<Bin>, entries: &[Entry<K>]) -> Vec<Bin> {
    let size = old.len();
    let mut out = empty_bins(2 * size);
    for (low, mut bin) in old.into_iter().enumerate() {
        if bin.order.is_empty() {
            continue;
        }
        let high = low + size;
        for i in bin.order {
            let slot = if entries[i].hash as usize & size == 0 {
                low
            } else {
                high
            };
            out[slot].order.push(i);
        }
        if bin.tree.is_none() {
            continue;
        }
        let split = !out[low].order.is_empty() && !out[high].order.is_empty();
        for i in [low, high] {
            if out[i].order.len() > 6 {
                if split {
                    out[i].treeify(entries);
                } else {
                    out[i].tree = bin.tree.take();
                }
            }
        }
    }
    out
}

#[derive(Default)]
struct Bin {
    order: Vec<usize>,
    tree: Option<Box<CollisionTree>>,
}
impl Bin {
    fn treeify<K: JavaTraversalKey>(&mut self, entries: &[Entry<K>]) {
        let mut tree = CollisionTree {
            links: vec![Link::default()],
            root: 0,
        };
        for &id in &self.order {
            tree.insert(id, entries);
        }
        self.tree = Some(Box::new(tree));
        self.promote_root();
    }
    fn promote_root(&mut self) {
        if let Some(tree) = &self.tree {
            let root = tree.links[tree.root].id;
            let pos = self
                .order
                .iter()
                .position(|&i| i == root)
                .expect("tree root");
            self.order[..=pos].rotate_right(1);
        }
    }
}

// Tree bins still iterate linked entries, not sorted keys. Insertions put
// each new key after its parent, then move the balanced root to the front.
// Index zero denotes a black leaf.
#[derive(Default)]
struct Link {
    id: usize,
    up: usize,
    next: [usize; 2],
    red: bool,
}
struct CollisionTree {
    links: Vec<Link>,
    root: usize,
}
impl CollisionTree {
    fn insert<K: JavaTraversalKey>(&mut self, id: usize, entries: &[Entry<K>]) -> usize {
        let mut up = 0;
        let mut side = 0;
        let mut at = self.root;
        while at != 0 {
            up = at;
            side = usize::from(entries[id].greater(&entries[self.links[at].id]));
            at = self.links[at].next[side];
        }
        let node = self.links.len();
        self.links.push(Link {
            id,
            up,
            next: [0; 2],
            red: true,
        });
        if up == 0 {
            self.root = node;
        } else {
            self.links[up].next[side] = node;
        }
        self.balance(node);
        self.links[up].id
    }
    fn rotate(&mut self, old: usize, side: usize) {
        let n = &mut self.links;
        let top = n[old].next[side];
        let inner = n[top].next[1 - side];
        let parent = n[old].up;
        n[old].next[side] = inner;
        if inner != 0 {
            n[inner].up = old;
        }
        n[top].up = parent;
        if parent == 0 {
            self.root = top;
        } else {
            let old_side = usize::from(n[parent].next[1] == old);
            n[parent].next[old_side] = top;
        }
        n[top].next[1 - side] = old;
        n[old].up = top;
    }
    fn balance(&mut self, mut node: usize) {
        loop {
            let parent = self.links[node].up;
            if !self.links[parent].red {
                break;
            }
            let grand = self.links[parent].up;
            let side = usize::from(self.links[grand].next[1] == parent);
            let uncle = self.links[grand].next[1 - side];
            if self.links[uncle].red {
                self.links[parent].red = false;
                self.links[uncle].red = false;
                self.links[grand].red = true;
                node = grand;
            } else {
                let pivot = if self.links[parent].next[side] == node {
                    parent
                } else {
                    self.rotate(parent, 1 - side);
                    node
                };
                self.links[pivot].red = false;
                self.links[grand].red = true;
                self.rotate(grand, side);
                break;
            }
        }
        self.links[self.root].red = false;
    }
}
