/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! HTSJDK 5.0.0 builder for one reference of a BAM or Tabix index.
#![allow(non_snake_case)]

use super::{
    Bin, BinningIndexContent, BinningIndexContentBinList, Chunk, GenomicIndexUtil, LinearIndex,
};

/// The nested `BinningIndexBuilder.FeatureToBeIndexed` interface. Coordinates
/// are one-based and inclusive. Returning `None` requests bin calculation.
pub trait FeatureToBeIndexed {
    fn getStart(&self) -> i32;
    fn getEnd(&self) -> i32;
    fn getIndexingBin(&self) -> Option<i32>;
    fn getChunk(&self) -> Chunk;
}

#[derive(Debug)]
pub struct BinningIndexBuilder {
    reference_sequence: i32,
    bins: Vec<Option<Box<Bin>>>,
    bins_seen: i32,
    index: Vec<i64>,
    largest_index_seen: i32,
    fill_in_uninitialized_values: bool,
}

impl BinningIndexBuilder {
    /// Synchronize chunk handles explicitly shared across BAM indexers.
    pub(super) fn bin_mut(&mut self, number: i32) -> Option<&mut Bin> {
        self.bins
            .get_mut(number as usize)
            .and_then(Option::as_deref_mut)
    }

    /// Replace the stored file pointers. `locate` keeps their order and the value -1.
    pub(crate) fn relocate(&mut self, locate: impl Fn(i64) -> i64) {
        for bin in self.bins.iter_mut().flatten() {
            bin.relocate(&locate);
        }
        // A feature beyond the last window fails, but has been counted.
        let used = (self.largest_index_seen + 1) as usize;
        for offset in self.index.iter_mut().take(used) {
            *offset = locate(*offset);
        }
    }

    const UNINITIALIZED_WINDOW: i64 = -1;

    /// Create an index for a reference of unknown length.
    pub fn new(reference_sequence: i32) -> Self {
        Self::withSequenceLength(reference_sequence, 0)
    }

    pub fn withSequenceLength(reference_sequence: i32, sequence_length: i32) -> Self {
        Self::withOptions(reference_sequence, sequence_length, true)
    }

    /// A nonpositive length selects the full bin array. Set the last parameter
    /// to false when building input for a merge that requires -1 for gaps.
    pub fn withOptions(
        reference_sequence: i32,
        sequence_length: i32,
        fill_in_uninitialized_values: bool,
    ) -> Self {
        let max_bin = if sequence_length <= 0 {
            GenomicIndexUtil::MAX_BINS
        } else {
            // AbstractBAMFileIndex.getMaxBinNumberForSequenceLength
            GenomicIndexUtil::LEVEL_STARTS[5] + (sequence_length >> LinearIndex::BAM_LIDX_SHIFT)
        };
        Self {
            reference_sequence,
            bins: vec![None; max_bin as usize + 1],
            bins_seen: 0,
            index: vec![Self::UNINITIALIZED_WINDOW; LinearIndex::MAX_LINEAR_INDEX_SIZE as usize],
            largest_index_seen: -1,
            fill_in_uninitialized_values,
        }
    }

    /// Record one feature, coalescing chunks and retaining the lowest file
    /// offset in each overlapped 16,384-base window.
    pub fn processFeature(&mut self, feature: &dyn FeatureToBeIndexed) -> Result<(), String> {
        let number = feature
            .getIndexingBin()
            .unwrap_or_else(|| Self::computeIndexingBin(feature));
        let length = self.bins.len();
        let slot = self
            .bins
            .get_mut(number as usize)
            .ok_or_else(|| format!("Index {number} out of bounds for length {length}"))?;
        let bin = slot.get_or_insert_with(|| {
            self.bins_seen += 1;
            Box::new(Bin::new(self.reference_sequence, number))
        });
        let chunk = feature.getChunk();
        let offset = chunk.getChunkStart();
        bin.addChunk(chunk)?;

        let end = feature.getEnd();
        let (first, last) = if end == GenomicIndexUtil::UNSET_GENOMIC_LOCATION {
            // samtools compatibility at a window boundary for unset ends.
            let window =
                LinearIndex::convertToLinearIndexOffset(feature.getStart().wrapping_sub(1));
            (window, window)
        } else {
            (
                LinearIndex::convertToLinearIndexOffset(feature.getStart()),
                LinearIndex::convertToLinearIndexOffset(end),
            )
        };
        self.largest_index_seen = self.largest_index_seen.max(last);
        for window in first..=last {
            let value = self.index.get_mut(window as usize).ok_or_else(|| {
                format!(
                    "Index {window} out of bounds for length {}",
                    LinearIndex::MAX_LINEAR_INDEX_SIZE
                )
            })?;
            if *value == Self::UNINITIALIZED_WINDOW || offset < *value {
                *value = offset;
            }
        }
        Ok(())
    }

    /// Call after all features have been processed. The returned index owns
    /// a snapshot of the builder's bins and linear entries.
    pub fn generateIndexContent(&mut self) -> Option<BinningIndexContent> {
        if self.bins_seen == 0 {
            return None;
        }
        let length = (self.largest_index_seen + 1) as usize;
        let windows = self.index.get_mut(..length)?;
        if self.fill_in_uninitialized_values {
            let mut last = 0;
            for offset in windows.iter_mut() {
                if *offset == Self::UNINITIALIZED_WINDOW {
                    *offset = last;
                } else {
                    last = *offset;
                }
            }
        }
        Some(BinningIndexContent::new(
            self.reference_sequence,
            BinningIndexContentBinList::from_sparse(self.bins.clone(), self.bins_seen),
            LinearIndex::new(self.reference_sequence, 0, windows.to_vec()),
        ))
    }

    fn computeIndexingBin(feature: &dyn FeatureToBeIndexed) -> i32 {
        let start = feature.getStart().wrapping_sub(1);
        let end = feature.getEnd();
        // The binning utility takes zero-based half-open coordinates.
        GenomicIndexUtil::regionToBin(start, if end <= 0 { start.wrapping_add(1) } else { end })
    }
}
