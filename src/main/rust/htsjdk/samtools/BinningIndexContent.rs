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

//! In-memory binning and linear index for a single BAM or Tabix reference.
#![allow(non_snake_case)]

use super::{
    bin_list::unsupported_remove, util::IteratorError, Bin, BinIteratorError, Chunk,
    GenomicIndexUtil, LinearIndex,
};

/// HTSJDK's nested `BinningIndexContent.BinList`. The separate top-level
/// `BinList` describes candidate bins, including those absent from the index.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct BinningIndexContentBinList {
    // Keep empty slots the size of a pointer, as in Java's sparse array.
    bins: Vec<Option<Box<Bin>>>,
    // Out-of-hierarchy slots follow the ordinary array in ascending order.
    // They remain addressable and serializable without allocating all holes.
    extra_slots: Option<Box<[i32]>>,
    pub numberOfNonNullBins: i32,
    pub maxBinNumber: i32,
}

impl BinningIndexContentBinList {
    /// The supplied count is retained independently of the array contents.
    pub fn new(bins: Vec<Option<Bin>>, number_of_non_null_bins: i32) -> Self {
        Self::from_sparse(
            bins.into_iter().map(|bin| bin.map(Box::new)).collect(),
            number_of_non_null_bins,
        )
    }

    const STANDARD_SLOTS: usize = GenomicIndexUtil::MAX_BINS as usize + 1;

    pub(super) fn from_sparse(mut bins: Vec<Option<Box<Bin>>>, count: i32) -> Self {
        let max_bin = (bins.len() as i32).wrapping_sub(1);
        let extra_slots = if bins.len() > Self::STANDARD_SLOTS {
            let mut slots = Vec::new();
            let prefix = bins[..Self::STANDARD_SLOTS]
                .iter()
                .rposition(Option::is_some)
                .map_or(0, |i| i + 1);
            let mut n = 0;
            bins.retain(|entry| {
                let slot = n;
                n += 1;
                if slot < Self::STANDARD_SLOTS {
                    return slot < prefix;
                }
                if entry.is_some() {
                    slots.push(slot as i32);
                    true
                } else {
                    false
                }
            });
            Some(slots.into_boxed_slice())
        } else {
            None
        };
        Self {
            numberOfNonNullBins: count,
            maxBinNumber: max_bin,
            bins,
            extra_slots,
        }
    }

    pub(crate) fn from_tabix(
        mut bins: Vec<Option<Box<Bin>>>,
        extra: std::collections::BTreeMap<i32, Box<Bin>>,
        count: i32,
    ) -> Self {
        let Some((&max_bin, _)) = extra.last_key_value() else {
            return Self::from_sparse(bins, count);
        };
        while matches!(bins.last(), Some(None)) {
            bins.pop();
        }
        let mut slots = Vec::with_capacity(extra.len());
        for (number, bin) in extra {
            slots.push(number);
            bins.push(Some(bin));
        }
        Self {
            numberOfNonNullBins: count,
            maxBinNumber: max_bin,
            bins,
            extra_slots: Some(slots.into_boxed_slice()),
        }
    }

    /// Missing and out-of-range high bin numbers both yield `None`. Negative
    /// indices return the Java array bounds error.
    pub fn getBin(&self, number: i32) -> Result<Option<&Bin>, String> {
        if number < 0 {
            return Err(format!(
                "Index {number} out of bounds for length {}",
                i64::from(self.maxBinNumber) + 1
            ));
        }
        let slot = number as usize;
        let Some(slots) = &self.extra_slots else {
            return Ok(self.bins.get(slot).and_then(Option::as_deref));
        };
        let end = self.bins.len() - slots.len();
        if slot < end {
            return Ok(self.bins[slot].as_deref());
        }
        Ok(slots
            .binary_search(&number)
            .ok()
            .and_then(|i| self.bins[end + i].as_deref()))
    }

    pub const fn getNumberOfNonNullBins(&self) -> i32 {
        self.numberOfNonNullBins
    }

    /// Iterate over populated slots in ascending order of array index.
    pub fn iterator(&self) -> BinningIndexContentBinIterator<'_> {
        BinningIndexContentBinIterator {
            remaining: self.bins.iter(),
        }
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> i32 {
        let end = self.bins.len() - self.extra_slots.as_ref().map_or(0, |slots| slots.len());
        let mut array_hash = self.bins[..end].iter().fold(1, |hash, slot| {
            hash_step(hash, slot.as_deref().map_or(0, Bin::hashCode))
        });
        if let Some(slots) = &self.extra_slots {
            // Arrays.hashCode includes every null slot. Skip the intervening
            // zero contributions with one wrapping multiplication per gap.
            let mut next = end as u32;
            for (&slot, bin) in slots.iter().zip(&self.bins[end..]) {
                let gap = slot as u32 - next;
                array_hash = hash_step(
                    array_hash.wrapping_mul(31_i32.wrapping_pow(gap)),
                    bin.as_deref().map_or(0, Bin::hashCode),
                );
                next = slot as u32 + 1;
            }
            let gap = (self.maxBinNumber as u32)
                .wrapping_add(1)
                .saturating_sub(next);
            array_hash = array_hash.wrapping_mul(31_i32.wrapping_pow(gap));
        }
        hash_step(
            hash_step(array_hash, self.numberOfNonNullBins),
            self.maxBinNumber,
        )
    }
}

/// The populated-bin iterator visits array slots, regardless of the supplied count.
pub struct BinningIndexContentBinIterator<'a> {
    remaining: std::slice::Iter<'a, Option<Box<Bin>>>,
}

impl<'a> BinningIndexContentBinIterator<'a> {
    /// Skip empty slots without consuming the next populated bin.
    pub fn hasNext(&mut self) -> bool {
        while matches!(self.remaining.as_slice().first(), Some(None)) {
            self.remaining.next();
        }
        !self.remaining.as_slice().is_empty()
    }

    /// Java next() returns the original bin, including all of its chunks.
    pub fn nextOrError(&mut self) -> Result<&'a Bin, BinIteratorError> {
        self.next().ok_or(BinIteratorError::NoSuchElementException)
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        unsupported_remove()
    }
}

impl<'a> Iterator for BinningIndexContentBinIterator<'a> {
    type Item = &'a Bin;

    fn next(&mut self) -> Option<Self::Item> {
        self.remaining.find_map(Option::as_deref)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.remaining.len()))
    }
}

impl<'a> IntoIterator for &'a BinningIndexContentBinList {
    type Item = &'a Bin;
    type IntoIter = std::iter::FilterMap<
        std::slice::Iter<'a, Option<Box<Bin>>>,
        fn(&'a Option<Box<Bin>>) -> Option<&'a Bin>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        self.bins.iter().filter_map(Option::as_deref)
    }
}

fn hash_step(previous: i32, value: i32) -> i32 {
    previous.wrapping_mul(31).wrapping_add(value)
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct BinningIndexContent {
    reference_sequence: i32,
    bins: BinningIndexContentBinList,
    linear_index: LinearIndex,
}

impl BinningIndexContent {
    pub fn new(
        reference_sequence: i32,
        bins: BinningIndexContentBinList,
        linear_index: LinearIndex,
    ) -> Self {
        Self {
            reference_sequence,
            bins,
            linear_index,
        }
    }

    pub const fn getReferenceSequence(&self) -> i32 {
        self.reference_sequence
    }

    /// Membership depends only on bin number, even for a different reference.
    pub fn containsBin(&self, bin: &Bin) -> Result<bool, String> {
        Ok(self.bins.getBin(bin.getBinNumber())?.is_some())
    }

    pub const fn getBins(&self) -> &BinningIndexContentBinList {
        &self.bins
    }

    pub const fn getNumberOfNonNullBins(&self) -> i32 {
        self.bins.getNumberOfNonNullBins()
    }

    /// An owned snapshot in bin order and then chunk order.
    pub fn getAllChunks(&self) -> Vec<Chunk> {
        self.bins
            .iterator()
            .flat_map(Bin::getChunkList)
            .copied()
            .collect()
    }

    pub const fn getLinearIndex(&self) -> &LinearIndex {
        &self.linear_index
    }

    /// Both query coordinates are one-based and inclusive. No candidate
    /// chunks gives `None`. A linear-index cutoff that removes every
    /// candidate instead returns `Some` containing an empty vector.
    pub fn getChunksOverlapping(
        &self,
        start_pos: i32,
        end_pos: i32,
    ) -> Result<Option<Vec<Chunk>>, String> {
        let Some(candidates) = GenomicIndexUtil::regionToBins(start_pos, end_pos) else {
            return Ok(None);
        };
        let mut chunks = Vec::new();
        for number in candidates.iter() {
            if let Some(bin) = self.bins.getBin(number)? {
                chunks.extend_from_slice(bin.getChunkList());
            }
        }
        if chunks.is_empty() {
            return Ok(None);
        }
        let minimum = self.linear_index.getMinimumOffset(start_pos)?;
        Ok(Some(Chunk::optimizeChunkList(&mut chunks, minimum)))
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> i32 {
        hash_step(
            hash_step(self.reference_sequence, self.bins.hashCode()),
            self.linear_index.hashCode(),
        )
    }
}
