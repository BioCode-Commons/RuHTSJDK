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

//! Candidate bins selected by a query on a single reference.
#![allow(non_snake_case)]

use super::{Bin, CandidateBins};

/// A set of bin numbers, independent of the bins actually present on disk.
/// Use `BinningIndexContentBinList` for the populated, sparse index.
#[derive(Clone, Debug)]
pub struct BinList {
    reference_sequence: i32,
    bins: CandidateBins,
}

impl BinList {
    pub fn new(reference_sequence: i32, bins: CandidateBins) -> Self {
        Self {
            reference_sequence,
            bins,
        }
    }

    pub const fn getReferenceSequence(&self) -> i32 {
        self.reference_sequence
    }

    pub const fn getBins(&self) -> &CandidateBins {
        &self.bins
    }

    /// Each iteration creates new bins without chunks, in ascending bit order.
    pub fn iterator(&self) -> BinIterator<'_> {
        BinIterator {
            list: self,
            from: 0,
        }
    }
}

impl<'a> IntoIterator for &'a BinList {
    type Item = Bin;
    type IntoIter = BinIterator<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iterator()
    }
}

/// Exhaustion is represented by `None` in Rust's iterator interface.
pub struct BinIterator<'a> {
    list: &'a BinList,
    from: i32,
}

impl Iterator for BinIterator<'_> {
    type Item = Bin;

    fn next(&mut self) -> Option<Bin> {
        let index = self.list.bins.nextSetBit(self.from).ok()?;
        if index < 0 {
            return None;
        }
        self.from = index + 1;
        Some(Bin::new(self.list.reference_sequence, index))
    }
}
