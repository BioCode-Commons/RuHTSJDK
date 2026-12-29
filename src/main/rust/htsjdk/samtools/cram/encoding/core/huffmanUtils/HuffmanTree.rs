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
use java_behavior::object_sort::{sort_order, SortFailure};
use std::{collections::BTreeMap, convert::Infallible};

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
    /// Fails where Java's sort finds out that overflowing frequencies contradict each other.
    pub fn buildTree(
        frequencies: impl IntoIterator<Item = (T, MutableInt)>,
    ) -> Result<Option<Self>, String> {
        let mut items: Vec<Self> = frequencies
            .into_iter()
            .map(|(symbol, count)| Self::Leaf(HuffmanLeaf::new(symbol, count.value)))
            .collect();
        if items.iter().any(|x| x.frequency() < 0)
            || items.iter().map(|v| i64::from(v.frequency())).sum::<i64>() > i64::from(i32::MAX)
        {
            // Overflow makes subtraction-based comparisons nontransitive. Then the order is
            // what the repeated sorts of the reference leave.
            while items.len() > 1 {
                let compare =
                    |a: usize, b: usize| Ok::<_, Infallible>(items[a].compareTo(&items[b]));
                let (order, sorted) = sort_order(items.len(), compare);
                sorted.map_err(|failure| match failure {
                    SortFailure::IllegalArgument(message) => message,
                    SortFailure::Comparison(never) => match never {},
                })?;
                let mut unsorted: Vec<_> = items.into_iter().map(Some).collect();
                items = order.iter().filter_map(|&i| unsorted[i].take()).collect();
                let left = items.remove(0);
                let right = items.remove(0);
                items.push(Self::Node(HuffmanNode::new(left, right)));
            }
            return Ok(items.pop());
        }
        let mut queue: BTreeMap<_, _> = items
            .into_iter()
            .enumerate()
            .map(|(i, tree)| ((tree.frequency(), i), tree))
            .collect();
        let mut index = queue.len();
        while queue.len() > 1 {
            let (Some((_, left)), Some((_, right))) = (queue.pop_first(), queue.pop_first()) else {
                break;
            };
            let branch = Self::Node(HuffmanNode::new(left, right));
            queue.insert((branch.frequency(), index), branch);
            index += 1;
        }
        Ok(queue.pop_first().map(|(_, tree)| tree))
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
