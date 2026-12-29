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

use super::{util::IteratorError, Bin, CandidateBins};

/// Exhaustion of either Java bin iterator includes a bin-specific message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BinIteratorError {
    NoSuchElementException,
}

impl BinIteratorError {
    pub const fn className(self) -> &'static str {
        "java.util.NoSuchElementException"
    }

    pub const fn getMessage(self) -> Option<&'static str> {
        Some("This BinIterator is currently empty")
    }

    // Throwable borrows its receiver, while the public accessors take a copy.
    pub(crate) fn class_ref(&self) -> &'static str {
        self.className()
    }

    pub(crate) fn message_ref(&self) -> Option<&'static str> {
        self.getMessage()
    }
}

impl std::fmt::Display for BinIteratorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.getMessage().unwrap_or_else(|| self.className()))
    }
}

impl std::error::Error for BinIteratorError {}

pub(super) fn unsupported_remove() -> Result<(), IteratorError> {
    Err(IteratorError::UnsupportedOperationException(Some(
        "Unable to remove from a bin iterator",
    )))
}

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

impl BinIterator<'_> {
    /// A bit remains precisely while the cursor precedes the exclusive high bit.
    pub fn hasNext(&self) -> bool {
        self.from < self.list.bins.length()
    }

    /// Java next(), including its exception at exhaustion.
    pub fn nextOrError(&mut self) -> Result<Bin, BinIteratorError> {
        self.next().ok_or(BinIteratorError::NoSuchElementException)
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        unsupported_remove()
    }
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
