/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Incrementally build per-contig bins from ordered feature positions.
#![allow(non_snake_case)]

use super::{LinearChrIndex, LinearIndex};
use crate::htsjdk::{
    samtools::{util::heap_limit, SAMSequenceDictionary},
    tribble::{
        index::{tabix::invalid, Block, ChrIndex, IndexCreator, MutableIndex, TribbleIndexCreator},
        Feature,
    },
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

pub struct LinearIndexCreator {
    input_file: PathBuf,
    bin_width: i32,
    metadata: TribbleIndexCreator,
    threshold: f64,
    occupied_limit: i64,
    chromosomes: Vec<LinearChrIndex>,
    blocks: Vec<Block>,
    /// Memory has run out, as it would again in `finalizeIndex`.
    exhausted: bool,
}

impl LinearIndexCreator {
    pub const DEFAULT_BIN_WIDTH: i32 = 8000;
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self::withBinSize(path, Self::DEFAULT_BIN_WIDTH)
    }

    pub fn withBinSize(path: impl AsRef<Path>, bin_size: i32) -> Self {
        Self {
            input_file: path.as_ref().to_owned(),
            bin_width: bin_size,
            metadata: TribbleIndexCreator::new(),
            threshold: LinearIndex::MAX_FEATURES_PER_BIN,
            occupied_limit: LinearIndex::MAX_BIN_WIDTH_FOR_OCCUPIED_CHR_INDEX,
            chromosomes: Vec::new(),
            blocks: Vec::new(),
            exhausted: false,
        }
    }
    /// Set explicit limits for the optimization performed by finalizeIndex.
    pub fn withOptimizationLimits(mut self, threshold: f64, occupied_limit: i64) -> Self {
        self.threshold = threshold;
        self.occupied_limit = occupied_limit;
        self
    }
    pub fn defaultBinSize(&self) -> i32 {
        Self::DEFAULT_BIN_WIDTH
    }
    pub fn getBinSize(&self) -> i32 {
        self.bin_width
    }
    pub fn addProperty(&mut self, key: &str, value: &str) {
        self.metadata.addProperty(key, value);
    }

    fn commit(&mut self, end: i64) -> io::Result<()> {
        if let Some(chr) = self.chromosomes.last_mut() {
            for i in 0..self.blocks.len() {
                let next = self.blocks.get(i + 1).map_or(end, Block::getStartPosition);
                if let Err(message) = self.blocks[i].setEndPosition(next) {
                    // Preserve the original partial commit on a bad offset.
                    for &block in &self.blocks[..i] {
                        chr.addBlock(block);
                    }
                    return Err(invalid(message));
                }
            }
            chr.appendCommittedBlocks(&mut self.blocks);
        }
        self.blocks.clear();
        Ok(())
    }
}

/// Bytes of a block and of the references to it on the heap of a JVM.
const BLOCK_IN_JAVA: usize = 40;

/// The number of bins after Java's loop `while (start > bins * width) bins++`, or None if it
/// adds bins until the memory is full. The product is an `int`. For a start in the last bins
/// below 2^31 it becomes negative, and the loop goes on until a later product is large enough.
fn bins(start: i32, mut bins: usize, width: i32) -> Option<usize> {
    let end = |bins: usize| (bins as i32).wrapping_mul(width);
    if start <= end(bins) {
        return Some(bins);
    }
    if start > 0 {
        let needed = 1 + (start - 1) / width;
        if needed as usize > bins && needed.checked_mul(width).is_some() {
            return Some(needed as usize);
        }
    }
    // The products repeat after this many bins.
    for _ in 0..1_u64 << (32 - width.trailing_zeros()) {
        bins += 1;
        if start <= end(bins) {
            return Some(bins);
        }
    }
    None
}

impl IndexCreator for LinearIndexCreator {
    type Output = LinearIndex;

    fn setIndexSequenceDictionary(&mut self, dict: &SAMSequenceDictionary) {
        self.metadata.setIndexSequenceDictionary(dict);
    }

    fn addFeature(&mut self, feature: &dyn Feature, file_position: i64) -> io::Result<()> {
        let name = feature
            .getContig()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Feature has no contig"))?;
        if self
            .chromosomes
            .last()
            .is_none_or(|last| last.getName() != name)
        {
            self.commit(file_position)?;
            self.chromosomes
                .push(LinearChrIndex::withBinWidth(name, self.bin_width));
            self.blocks.push(Block::new(file_position, 0));
        }
        // Bound the calculation before constructing bins. Java's loop does not end for a width of
        // zero.
        if self.bin_width <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Bin width must be positive",
            ));
        }
        let bins = bins(feature.getStart(), self.blocks.len(), self.bin_width);
        if bins != Some(self.blocks.len()) {
            let room = bins
                .ok_or_else(heap_limit::exhausted)
                .and_then(|bins| heap_limit::reserve(bins.saturating_mul(BLOCK_IN_JAVA)));
            if let Err(e) = room {
                self.exhausted = true;
                return Err(e);
            }
            self.blocks
                .resize(bins.unwrap_or_default(), Block::new(file_position, 0));
        }
        let current = self.chromosomes.last_mut().expect("current contig");
        current.updateLongestFeature(
            feature
                .getEnd()
                .wrapping_sub(feature.getStart())
                .wrapping_add(1),
        );
        current.incrementFeatureCount();
        Ok(())
    }

    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<LinearIndex> {
        if final_file_position == 0 {
            return Err(invalid("finalFilePosition != 0, -> 0"));
        }
        if self.exhausted {
            return Err(heap_limit::exhausted());
        }
        self.commit(final_file_position)?;
        let mut index = LinearIndex::new(&self.input_file)?;
        // Resolve duplicate contigs before optimizing any of them. Match
        // putChrIndex's first insertion order and last value, but borrow
        // the potentially large block tables until the winner is known.
        let mut slots = HashMap::new();
        let mut retained = Vec::new();
        for chr in &self.chromosomes {
            if let Some(&slot) = slots.get(chr.getName()) {
                retained[slot] = chr;
            } else {
                slots.insert(chr.getName(), retained.len());
                retained.push(chr);
            }
        }
        for (key, value) in self.metadata.getProperties() {
            index.addProperty(key, value);
        }
        index.finalizeIndex()?;
        // File errors must precede any density/width checks. Observe the
        // global option once, as in LinearIndex::optimizeWithLimits.
        let adaptive = LinearIndex::enableAdaptiveIndexing.load(Ordering::Relaxed);
        for chr in retained {
            let result = if adaptive {
                chr.optimizeWithLimits(self.threshold, self.occupied_limit)?
            } else {
                chr.clone()
            };
            index.putChrIndex(result);
        }
        Ok(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{htsjdk::tribble::SimpleFeature, throwable::throwable};

    #[test]
    fn a_position_without_a_bin_exhausts_the_memory() {
        let mut creator = LinearIndexCreator::new("x.vcf");
        let feature = |start| SimpleFeature::new("1", start, start);
        creator.addFeature(&feature(2_147_480_000), 1).unwrap();
        let class = |e| throwable(&e).unwrap().toString();
        let full = "java.lang.OutOfMemoryError: Java heap space";
        // No multiple of 8000 is between this and 2^31, also not modulo 2^32.
        let added = creator.addFeature(&feature(2_147_483_585), 2);
        assert_eq!(class(added.unwrap_err()), full);
        assert_eq!(class(creator.finalizeIndex(3).err().unwrap()), full);
    }

    #[test]
    fn bins_are_added_until_the_wrapped_product_is_large_enough() {
        assert_eq!(bins(8000, 1, 8000), Some(1));
        assert_eq!(bins(8001, 1, 8000), Some(2));
        assert_eq!(bins(-5, 1, 8000), Some(1));
        assert_eq!(bins(2_147_480_000, 1, 8000), Some(268_435));
        assert_eq!(bins(2_147_480_001, 1, 8000), Some(805_306));
        assert_eq!(bins(2_147_483_000, 268_435, 8000), Some(2_952_790));
        assert_eq!(bins(2_147_483_584, 1, 8000), Some(51_808_043));
        // After such a feature the product is large enough for all that lie before it.
        assert_eq!(bins(2_147_482_999, 2_952_790, 8000), Some(2_952_790));
        assert_eq!(bins(2_147_483_585, 1, 8000), None);
    }
}
