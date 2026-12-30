//! Frequency accumulation for CRAM byte and integer alphabets.
//!
//! Equal weights retain the traversal order of Java HashMap.compute.
//! Bucket order is observable through the resulting code lengths, so a
//! randomized Rust hash table would make the encoded bitstream unstable.
#![allow(non_snake_case)]
use super::{HuffmanParams, HuffmanTree};
use crate::htsjdk::samtools::cram::common::MutableInt;
use std::collections::BTreeMap;

pub struct HuffmanParamsCalculator<T> {
    entries: Vec<Entry<T>>,
    index: BTreeMap<T, usize>,
    buckets: Vec<Bucket>,
}
struct Entry<T> {
    symbol: T,
    frequency: MutableInt,
    hash: i32,
}

impl<T> Default for HuffmanParamsCalculator<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            index: BTreeMap::new(),
            buckets: (0..16).map(|_| Bucket::default()).collect(),
        }
    }
}
impl<T: Copy + Ord + Into<i32>> HuffmanParamsCalculator<T> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn addSymbolObservations(&mut self, symbol: T, n: i32) -> Result<(), String> {
        if n <= 0 {
            return Err("number of observations must be > 0".to_owned());
        }
        // compute checks the load factor before looking up the key, including
        // calls that only increment an existing counter.
        if self.entries.len() > self.buckets.len() / 4 * 3 {
            self.resize();
        }
        if let Some(&i) = self.index.get(&symbol) {
            self.entries[i].frequency.incrementValue(n);
            return Ok(());
        }
        let code = symbol.into();
        let hash = code ^ ((code as u32 >> 16) as i32);
        let i = self.entries.len();
        self.index.insert(symbol, i);
        self.entries.push(Entry {
            symbol,
            frequency: MutableInt::withValue(n),
            hash,
        });
        let capacity = self.buckets.len();
        let bucket = &mut self.buckets[hash as usize & (capacity - 1)];
        if let Some(tree) = &mut bucket.tree {
            let parent = tree.insert(hash, i);
            let at = bucket
                .order
                .iter()
                .position(|&id| id == parent)
                .expect("existing tree parent");
            bucket.order.insert(at + 1, i);
            bucket.front();
        } else {
            bucket.order.insert(0, i);
            if bucket.order.len() >= 8 {
                if capacity < 64 {
                    self.resize();
                } else {
                    bucket.treeify(&self.entries);
                }
            }
        }
        Ok(())
    }

    fn resize(&mut self) {
        let old = self.buckets.len();
        let mut buckets: Vec<_> = (0..old * 2).map(|_| Bucket::default()).collect();
        for (i, mut bin) in self.buckets.drain(..).enumerate() {
            if bin.order.is_empty() {
                continue;
            }
            let (lo, hi): (Vec<_>, Vec<_>) = bin
                .order
                .into_iter()
                .partition(|&id| self.entries[id].hash as usize & old == 0);
            let split = !lo.is_empty() && !hi.is_empty();
            for (slot, order) in [(i, lo), (i + old, hi)] {
                let b = &mut buckets[slot];
                b.order = order;
                if bin.tree.is_some() && b.order.len() > 6 {
                    if split {
                        b.treeify(&self.entries);
                    } else {
                        b.tree = bin.tree.take();
                    }
                }
            }
        }
        self.buckets = buckets;
    }

    pub fn getHuffmanParams(&self) -> Result<HuffmanParams<T>, String> {
        let entries = self.buckets.iter().flat_map(|b| &b.order).map(|&i| {
            let e = &self.entries[i];
            (e.symbol, e.frequency.clone())
        });
        HuffmanTree::tryBuildTree(entries)?
            .ok_or("no symbols to encode")?
            .getHuffmanParams()
    }
}

#[derive(Default)]
struct Bucket {
    order: Vec<usize>,
    tree: Option<Box<CollisionTree>>,
}
impl Bucket {
    fn treeify<T>(&mut self, entries: &[Entry<T>]) {
        let mut tree = CollisionTree::new();
        for &i in &self.order {
            tree.insert(entries[i].hash, i);
        }
        self.tree = Some(Box::new(tree));
        self.front();
    }
    fn front(&mut self) {
        if let Some(tree) = &self.tree {
            let id = tree.nodes[tree.root].entry;
            let pos = self
                .order
                .iter()
                .position(|&i| i == id)
                .expect("root in bucket");
            self.order[..=pos].rotate_right(1);
        }
    }
}

// Highly colliding integer keys use a red-black tree. Its topology matters
// because new keys follow their parent in traversal order and the root
// moves to the front after rebalancing. Index zero is the black sentinel.
#[derive(Default)]
struct Link {
    hash: i32,
    entry: usize,
    parent: usize,
    child: [usize; 2],
    red: bool,
}
struct CollisionTree {
    nodes: Vec<Link>,
    root: usize,
}
impl CollisionTree {
    fn new() -> Self {
        Self {
            nodes: vec![Link::default()],
            root: 0,
        }
    }
    fn insert(&mut self, hash: i32, entry: usize) -> usize {
        let mut parent = 0;
        let mut side = 0;
        let mut at = self.root;
        while at != 0 {
            parent = at;
            // Integer and Byte hash spreading is one-to-one for distinct values.
            side = usize::from(hash > self.nodes[parent].hash);
            at = self.nodes[parent].child[side];
        }
        let id = self.nodes.len();
        self.nodes.push(Link {
            hash,
            entry,
            parent,
            red: true,
            child: [0; 2],
        });
        if parent == 0 {
            self.root = id;
        } else {
            self.nodes[parent].child[side] = id;
        }
        self.balance(id);
        self.nodes[parent].entry
    }
    // Promote child[side], moving its inner subtree to the old root.
    fn rotate(&mut self, top: usize, side: usize) {
        let n = &mut self.nodes;
        let next = n[top].child[side];
        let parent = n[top].parent;
        let middle = n[next].child[1 - side];
        n[top].child[side] = middle;
        if middle != 0 {
            n[middle].parent = top;
        }
        n[next].parent = parent;
        if parent == 0 {
            self.root = next;
        } else {
            let index = usize::from(n[parent].child[1] == top);
            n[parent].child[index] = next;
        }
        n[next].child[1 - side] = top;
        n[top].parent = next;
    }
    fn balance(&mut self, mut id: usize) {
        loop {
            let parent = self.nodes[id].parent;
            if !self.nodes[parent].red {
                break;
            }
            let grand = self.nodes[parent].parent;
            let side = usize::from(self.nodes[grand].child[1] == parent);
            let uncle = self.nodes[grand].child[1 - side];
            if self.nodes[uncle].red {
                self.nodes[uncle].red = false;
                self.nodes[parent].red = false;
                self.nodes[grand].red = true;
                id = grand;
                continue;
            }
            let pivot = if self.nodes[parent].child[side] == id {
                parent
            } else {
                self.rotate(parent, 1 - side);
                id
            };
            self.nodes[pivot].red = false;
            self.nodes[grand].red = true;
            self.rotate(grand, side);
            break;
        }
        self.nodes[self.root].red = false;
    }
}
