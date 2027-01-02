/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Huffman tree construction and traversal in ascending symbol order.
#![allow(non_snake_case)]
use super::{HuffmanBitCode, HuffmanLeaf, HuffmanNode, HuffmanParams};
use crate::htsjdk::samtools::cram::common::MutableInt;
use std::collections::BTreeMap;

#[derive(Debug)]
pub enum HuffmanTree<T> {
    Leaf(HuffmanLeaf<T>),
    Node(HuffmanNode<T>),
}

impl<T: Copy + Ord> HuffmanTree<T> {
    pub fn frequency(&self) -> i32 {
        match self {
            Self::Leaf(leaf) => leaf.frequency,
            Self::Node(node) => node.frequency,
        }
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        self.frequency().wrapping_sub(other.frequency())
    }

    /// Pass the frequency entries in the source map's iteration order. A new
    /// branch sorts after any existing leaves and branches of equal weight.
    /// The legacy return type cannot express Java's comparator error. For
    /// that case only, preserve its earlier deterministic insertion order.
    /// Use tryBuildTree to distinguish invalid comparisons from an empty tree.
    pub fn buildTree(frequencies: impl IntoIterator<Item = (T, MutableInt)>) -> Option<Self> {
        Self::build_ordered(frequencies).unwrap_or_else(Self::legacy_tree)
    }

    /// Return the Java ordering error when wrapped counts violate comparison
    /// consistency. An empty input is a successful result with no tree.
    pub(crate) fn tryBuildTree(
        frequencies: impl IntoIterator<Item = (T, MutableInt)>,
    ) -> Result<Option<Self>, String> {
        Self::build_ordered(frequencies)
            .map_err(|_| "Comparison method violates its general contract!".to_owned())
    }

    fn build_ordered(
        frequencies: impl IntoIterator<Item = (T, MutableInt)>,
    ) -> Result<Option<Self>, Vec<Self>> {
        let items: Vec<Self> = frequencies
            .into_iter()
            .map(|(symbol, count)| Self::Leaf(HuffmanLeaf::new(symbol, count.value)))
            .collect();
        if items.iter().any(|x| x.frequency() < 0)
            || items.iter().map(|v| i64::from(v.frequency())).sum::<i64>() > i64::from(i32::MAX)
        {
            let Some(plan) = wrapping_plan(&items) else {
                return Err(items);
            };
            return Ok(Self::apply_plan(items, plan));
        }
        Ok(Self::ordinary_tree(items))
    }

    fn apply_plan(items: Vec<Self>, plan: Vec<(usize, usize)>) -> Option<Self> {
        let mut nodes: Vec<_> = items.into_iter().map(Some).collect();
        for (left, right) in plan {
            let first = nodes[left].take()?;
            let second = nodes[right].take()?;
            nodes[left] = Some(Self::Node(HuffmanNode::new(first, second)));
        }
        nodes.into_iter().flatten().next()
    }

    fn legacy_tree(mut items: Vec<Self>) -> Option<Self> {
        while items.len() > 1 {
            for i in 1..items.len() {
                let mut j = i;
                while j > 0 && items[j].compareTo(&items[j - 1]) < 0 {
                    items.swap(j, j - 1);
                    j -= 1;
                }
            }
            let left = items.remove(0);
            let right = items.remove(0);
            items.push(Self::Node(HuffmanNode::new(left, right)));
        }
        items.pop()
    }

    fn ordinary_tree(items: Vec<Self>) -> Option<Self> {
        let mut queue: BTreeMap<_, _> = items
            .into_iter()
            .enumerate()
            .map(|(i, tree)| ((tree.frequency(), i), tree))
            .collect();
        let mut index = queue.len();
        while queue.len() > 1 {
            let (_, left) = queue.pop_first()?;
            let (_, right) = queue.pop_first()?;
            let branch = Self::Node(HuffmanNode::new(left, right));
            queue.insert((branch.frequency(), index), branch);
            index += 1;
        }
        queue.pop_first().map(|(_, tree)| tree)
    }

    pub fn getCodeWords(
        &self,
        code: i32,
        length: i32,
        out: &mut BTreeMap<T, HuffmanBitCode<T>>,
    ) -> Result<(), String> {
        match self {
            Self::Leaf(leaf) => leaf.getCodeWords(code, length, out),
            Self::Node(node) => node.getCodeWords(code, length, out),
        }
    }
    pub fn getHuffmanParams(&self) -> Result<HuffmanParams<T>, String> {
        let mut words = BTreeMap::new();
        self.getCodeWords(0, 0, &mut words)?;
        let (symbols, lengths): (Vec<T>, Vec<i32>) = words
            .into_iter()
            .map(|(symbol, code)| (symbol, code.getCodeWordBitLength()))
            .unzip();
        Ok(HuffmanParams::new(symbols, lengths))
    }
}

// HuffmanTree.compareTo subtracts signed ints. If a frequency has wrapped,
// comparisons can form cycles. Only in that case must we reproduce the
// reference's run boundaries, comparison direction and merge thresholds.
// Keep the input trees intact until the ordering succeeds, so the original
// Option-only entry point can preserve its legacy result on comparator errors.
#[derive(Clone, Copy)]
struct Weighted {
    slot: usize,
    weight: i32,
}
impl Weighted {
    fn less(self, other: Self) -> bool {
        self.weight.wrapping_sub(other.weight) < 0
    }
}

fn wrapping_plan<T: Copy + Ord>(items: &[HuffmanTree<T>]) -> Option<Vec<(usize, usize)>> {
    let mut keys: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(slot, tree)| Weighted {
            slot,
            weight: tree.frequency(),
        })
        .collect();
    let mut merges = Vec::with_capacity(keys.len());
    while keys.len() > 1 {
        order_wrapped(&mut keys)?;
        let first = keys.remove(0);
        let second = keys.remove(0);
        merges.push((first.slot, second.slot));
        keys.push(Weighted {
            slot: first.slot,
            weight: first.weight.wrapping_add(second.weight),
        });
    }
    Some(merges)
}

fn order_wrapped(keys: &mut [Weighted]) -> Option<()> {
    let mut min = keys.len();
    let mut odd = 0;
    while min >= 32 {
        odd |= min & 1;
        min >>= 1;
    }
    min += odd;
    let mut at = 0;
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut threshold = 7;
    while at < keys.len() {
        let limit = keys.len().min(at + min);
        let mut end = at + 1;
        if end < keys.len() {
            let descending = keys[end].less(keys[at]);
            end += 1;
            while end < keys.len() && keys[end].less(keys[end - 1]) == descending {
                end += 1;
            }
            if descending {
                keys[at..end].reverse();
            }
        }
        while end < limit {
            let pivot = keys[end];
            let (mut low, mut high) = (at, end);
            while low < high {
                let mid = low + (high - low) / 2;
                if pivot.less(keys[mid]) {
                    high = mid;
                } else {
                    low = mid + 1;
                }
            }
            keys[low..=end].rotate_right(1);
            end += 1;
        }
        runs.push((at, end - at));
        at = end;
        while runs.len() > 1 {
            let mut i = runs.len() - 2;
            if (i > 0 && runs[i - 1].1 <= runs[i].1 + runs[i + 1].1)
                || (i > 1 && runs[i - 2].1 <= runs[i - 1].1 + runs[i].1)
            {
                if runs[i - 1].1 < runs[i + 1].1 {
                    i -= 1;
                }
            } else if runs[i].1 > runs[i + 1].1 {
                break;
            }
            merge_at(keys, &mut runs, i, &mut threshold)?;
        }
    }
    while runs.len() > 1 {
        let mut i = runs.len() - 2;
        if i > 0 && runs[i - 1].1 < runs[i + 1].1 {
            i -= 1;
        }
        merge_at(keys, &mut runs, i, &mut threshold)?;
    }
    Some(())
}

// Search from the relevant end. Equality belongs to the earlier run.
fn gallop(key: Weighted, run: &[Weighted], after_equal: bool, from_end: bool) -> usize {
    let before = |i: usize| {
        let order = key.weight.wrapping_sub(run[i].weight);
        order > 0 || (after_equal && order == 0)
    };
    let n = run.len();
    let (mut low, mut high);
    let mut step = 1;
    if from_end {
        if before(n - 1) {
            return n;
        }
        high = n - 1;
        while step < n && !before(n - 1 - step) {
            high = n - 1 - step;
            step = step * 2 + 1;
        }
        low = n.saturating_sub(step);
    } else {
        if !before(0) {
            return 0;
        }
        low = 1;
        while step < n && before(step) {
            low = step + 1;
            step = step * 2 + 1;
        }
        high = step.min(n);
    }
    while low < high {
        let mid = low + (high - low) / 2;
        if before(mid) {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

fn merge_at(
    keys: &mut [Weighted],
    runs: &mut Vec<(usize, usize)>,
    i: usize,
    threshold: &mut i32,
) -> Option<()> {
    let (start, len) = runs[i];
    let (mid, right_len) = runs.remove(i + 1);
    runs[i].1 += right_len;
    let begin = start + gallop(keys[mid], &keys[start..mid], true, false);
    if begin == mid {
        return Some(());
    }
    let end = mid + gallop(keys[mid - 1], &keys[mid..mid + right_len], false, true);
    if mid == end {
        return Some(());
    }
    let backwards = mid - begin > end - mid;
    let copied = keys[begin..end].to_vec();
    let (mut left, mut right) = copied.split_at(len - (begin - start));
    let mut out = &mut keys[begin..end];
    let mut take = |run: &mut &[Weighted], n: usize| {
        let buf = std::mem::take(&mut out);
        if backwards {
            let (kept, picked) = run.split_at(run.len() - n);
            let (remaining, tail) = buf.split_at_mut(buf.len() - n);
            tail.copy_from_slice(picked);
            out = remaining;
            *run = kept;
        } else {
            let (picked, kept) = run.split_at(n);
            let (head, remaining) = buf.split_at_mut(n);
            head.copy_from_slice(picked);
            out = remaining;
            *run = kept;
        }
    };
    take(if backwards { &mut left } else { &mut right }, 1);
    let mut trigger = *threshold;
    let can_continue =
        |l: usize, r: usize| l > usize::from(!backwards) && r > usize::from(backwards);
    'merge: while can_continue(left.len(), right.len()) {
        let (mut l, mut r) = (0, 0);
        while l < trigger && r < trigger {
            let (a, b) = if backwards {
                (left[left.len() - 1], right[right.len() - 1])
            } else {
                (left[0], right[0])
            };
            if b.less(a) != backwards {
                take(&mut right, 1);
                r += 1;
                l = 0;
            } else {
                take(&mut left, 1);
                l += 1;
                r = 0;
            }
            if !can_continue(left.len(), right.len()) {
                break 'merge;
            }
        }
        loop {
            let pos = gallop(
                if backwards {
                    right[right.len() - 1]
                } else {
                    right[0]
                },
                left,
                true,
                backwards,
            );
            let l = if backwards { left.len() - pos } else { pos };
            take(&mut left, l);
            if !can_continue(left.len(), right.len()) {
                break 'merge;
            }
            take(&mut right, 1);
            if !can_continue(left.len(), right.len()) {
                break 'merge;
            }
            let pos = gallop(
                if backwards {
                    left[left.len() - 1]
                } else {
                    left[0]
                },
                right,
                false,
                backwards,
            );
            let r = if backwards { right.len() - pos } else { pos };
            take(&mut right, r);
            if !can_continue(left.len(), right.len()) {
                break 'merge;
            }
            take(&mut left, 1);
            if !can_continue(left.len(), right.len()) {
                break 'merge;
            }
            trigger -= 1;
            if l < 7 && r < 7 {
                break;
            }
        }
        trigger = trigger.max(0) + 2;
    }
    *threshold = trigger.max(1);
    if (!backwards && left.is_empty()) || (backwards && right.is_empty()) {
        return None;
    }
    if backwards {
        let n = left.len();
        take(&mut left, n);
        let n = right.len();
        take(&mut right, n);
    } else {
        let n = right.len();
        take(&mut right, n);
        let n = left.len();
        take(&mut left, n);
    }
    Some(())
}
