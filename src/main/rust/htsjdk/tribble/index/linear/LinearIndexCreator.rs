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
    samtools::SAMSequenceDictionary,
    tribble::{
        index::{Block, ChrIndex, IndexCreator, MutableIndex, TribbleIndexCreator},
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
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
                }
            }
            chr.appendCommittedBlocks(&mut self.blocks);
        }
        self.blocks.clear();
        Ok(())
    }
}

impl IndexCreator for LinearIndexCreator {
    type Output = LinearIndex;

    fn requiresIndexSequenceDictionary(&self) -> bool {
        true
    }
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
        // Bound the calculation before constructing bins. Java's loop can
        // fail to advance for zero widths or a wrapped 32-bit product.
        if self.bin_width <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Bin width must be positive",
            ));
        }
        if feature.getStart() > 0 {
            let needed = 1 + (feature.getStart() - 1) / self.bin_width;
            if needed.checked_mul(self.bin_width).is_none() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Bin coordinate overflow",
                ));
            }
            if (needed as usize) > self.blocks.len() {
                self.blocks
                    .resize(needed as usize, Block::new(file_position, 0));
            }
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
        crate::htsjdk::utils::ValidationUtils::validateArg(
            final_file_position != 0,
            "finalFilePosition != 0, -> 0",
        )
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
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
