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

//! Linear BAM index entries for one reference, possibly a slice of the full index.
#![allow(non_snake_case)]

use super::GenomicIndexUtil;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LinearIndex {
    reference_sequence: i32,
    index_start: i32,
    entries: Vec<i64>,
}

impl LinearIndex {
    pub const MAX_LINEAR_INDEX_SIZE: i32 = GenomicIndexUtil::MAX_LINEAR_INDEX_SIZE;
    pub const BAM_LIDX_SHIFT: i32 = 14;

    pub fn new(reference_sequence: i32, index_start: i32, entries: Vec<i64>) -> Self {
        Self {
            reference_sequence,
            index_start,
            entries,
        }
    }

    pub const fn getReferenceSequence(&self) -> i32 {
        self.reference_sequence
    }
    pub fn size(&self) -> i32 {
        self.entries.len() as i32
    }

    /// Index by absolute window number, relative to the stored slice.
    pub fn get(&self, index: i32) -> Result<i64, String> {
        let relative = index.wrapping_sub(self.index_start);
        self.entries.get(relative as usize).copied().ok_or_else(|| {
            format!(
                "Index {relative} out of bounds for length {}",
                self.entries.len()
            )
        })
    }

    pub const fn convertToLinearIndexOffset(contig_pos: i32) -> i32 {
        if contig_pos <= 0 {
            0
        } else {
            (contig_pos - 1) >> Self::BAM_LIDX_SHIFT
        }
    }

    /// An offset past the stored slice gives zero. A query before its start
    /// raises the same bounds error as a direct lookup in HTSJDK.
    pub fn getMinimumOffset(&self, start_pos: i32) -> Result<i64, String> {
        let window = Self::convertToLinearIndexOffset(start_pos);
        if window.wrapping_sub(self.index_start) < self.size() {
            self.get(window)
        } else {
            Ok(0)
        }
    }

    pub fn getIndexEntries(&self) -> &[i64] {
        &self.entries
    }
    /// Mutable form of Java's direct array access.
    pub fn getIndexEntriesMut(&mut self) -> &mut [i64] {
        &mut self.entries
    }
    pub const fn getIndexStart(&self) -> i32 {
        self.index_start
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    /// Combine Java Objects.hash for the two identifiers with Arrays.hashCode for long[].
    pub fn hashCode(&self) -> i32 {
        let step = |h: i32, x: i32| h.wrapping_mul(31).wrapping_add(x);
        let ids = step(step(1, self.reference_sequence), self.index_start);
        let values = self
            .entries
            .iter()
            .fold(1, |h, &v| step(h, (v ^ (v >> 32)) as i32));
        step(ids, values)
    }
}
