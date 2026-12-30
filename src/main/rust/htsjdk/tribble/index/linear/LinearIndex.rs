/*
 * Copyright (c) 2009-2010 by The Broad Institute, Inc.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Tribble linear indexes. Genomic coordinates are one-based and inclusive.
//! Each per-contig block records a half-open byte range in the feature file.
#![allow(non_snake_case)]

use crate::htsjdk::{
    samtools::util::TupleElement,
    tribble::{
        index::{AbstractIndex, Block, ChrIndex, IndexType},
        util::{LittleEndianInputStream, LittleEndianOutputStream},
    },
};
use std::{
    borrow::Cow,
    io::{self, Read, Write},
    sync::atomic::{AtomicBool, Ordering},
};

pub type LinearIndex = AbstractIndex<LinearChrIndex>;

static ADAPTIVE: AtomicBool = AtomicBool::new(true);
const MAX_BIN_WIDTH: i32 = 1_000_000_000;

impl AbstractIndex<LinearChrIndex> {
    /// Default JVM settings. The explicit threshold overload also accepts
    /// custom values without relying on Java system properties.
    pub const MAX_FEATURES_PER_BIN: f64 = 100.0;
    /// The occupied chromosome width limit in bases. Zero disables this
    /// extra limit but still checks for overflow and the absolute width cap.
    pub const MAX_BIN_WIDTH_FOR_OCCUPIED_CHR_INDEX: i64 = 1_024_000;
    #[allow(non_upper_case_globals)]
    pub const enableAdaptiveIndexing: &'static AtomicBool = &ADAPTIVE;

    pub fn optimize(&self) -> io::Result<Self> {
        self.optimizeWithThreshold(Self::MAX_FEATURES_PER_BIN)
    }

    /// Returns an owned index even when adaptive indexing is disabled.
    pub fn optimizeWithThreshold(&self, threshold: f64) -> io::Result<Self> {
        self.optimizeWithLimits(threshold, Self::MAX_BIN_WIDTH_FOR_OCCUPIED_CHR_INDEX)
    }

    /// Explicit equivalents of the two HTSJDK linear-index system properties.
    /// Per-call limits let different readers coexist without global mutation.
    pub fn optimizeWithLimits(&self, threshold: f64, occupied_limit: i64) -> io::Result<Self> {
        if !Self::enableAdaptiveIndexing.load(Ordering::Relaxed) {
            return Ok(self.clone());
        }
        let mut optimized = Self::fromParent(self);
        for index in self.getChrIndices() {
            optimized.putChrIndex(index.optimizeWithLimits(threshold, occupied_limit)?);
        }
        Ok(optimized)
    }

    /// Explicit timestamp override, including the -1 sentinel.
    pub fn setTS(&mut self, ts: i64) {
        self.timestamp = ts;
    }

    pub fn writeTable(&self, mut output: impl Write) -> io::Result<()> {
        writeln!(
            output,
            "chr binWidth avg.feature.size nFeatures.total block.id start.pos size nFeatures"
        )?;
        for chr in self.getChrIndices() {
            chr.require_blocks()?;
            let average = chr.getAverageFeatureSize();
            let formatted = Self::two_decimals(average);
            for (i, block) in chr.blocks.iter().enumerate() {
                writeln!(
                    output,
                    "{} {} {} {} {} {} {} {}",
                    chr.name,
                    chr.bin_width,
                    formatted,
                    chr.features,
                    i,
                    (i as i32).wrapping_mul(chr.bin_width),
                    block.getSize(),
                    (block.getSize() as f64 / average) as i32
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default)]
pub struct LinearChrIndex {
    name: String,
    bin_width: i32,
    longest_feature: i32,
    features: i32,
    blocks: Vec<Block>,
    old_v3: bool,
    // The zero-argument Java constructor has no list until read allocates
    // one. This differs from a valid index with an empty list.
    blocks_initialized: bool,
}

impl LinearChrIndex {
    // The original private helper has no production callers. Preserve Java
    // UTF-16 code units including an unpaired surrogate.
    #[allow(dead_code)]
    fn dupString(c: u16, n_copies: i32) -> io::Result<Vec<u16>> {
        let n = usize::try_from(n_copies).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("NegativeArraySizeException: {n_copies}"),
            )
        })?;
        Ok(vec![c; n])
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn withBinWidth(name: &str, bin_width: i32) -> Self {
        Self {
            name: name.to_owned(),
            bin_width,
            blocks_initialized: true,
            ..Self::default()
        }
    }

    pub fn addBlock(&mut self, block: Block) {
        self.blocks_initialized = true;
        self.blocks.push(block);
    }
    // A newly committed contig has no prior blocks. Move its backing
    // storage directly. A retry after an error may already have a prefix.
    pub(super) fn appendCommittedBlocks(&mut self, blocks: &mut Vec<Block>) {
        self.blocks_initialized = true;
        if self.blocks.is_empty() {
            std::mem::swap(&mut self.blocks, blocks);
        } else {
            self.blocks.append(blocks);
        }
    }

    fn require_blocks(&self) -> io::Result<()> {
        if self.blocks_initialized {
            Ok(())
        } else {
            Err(io::Error::other("NullPointerException"))
        }
    }

    pub fn getNBlocks(&self) -> i32 {
        self.blocks.len() as i32
    }
    pub fn getNFeatures(&self) -> i32 {
        self.features
    }
    pub fn incrementFeatureCount(&mut self) {
        self.features = self.features.wrapping_add(1);
    }
    pub fn updateLongestFeature(&mut self, feature_length: i32) {
        self.longest_feature = self.longest_feature.max(feature_length);
    }
    pub fn getTotalSize(&self) -> i64 {
        self.blocks
            .iter()
            .fold(0_i64, |n, b| n.wrapping_add(b.getSize()))
    }
    pub fn getAverageFeatureSize(&self) -> f64 {
        self.getTotalSize() as f64 / f64::from(self.features)
    }
    pub fn getFeaturesPerBlock(&self) -> f64 {
        f64::from(self.features) / f64::from(self.getNBlocks())
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        let combine = |h: i32, v: i32| h.wrapping_mul(31).wrapping_add(v);
        let blocks = self.getAllBlocks().map_or(0, |blocks| {
            blocks.iter().map(Block::hashCode).fold(1, combine)
        });
        [
            self.bin_width,
            self.longest_feature,
            self.features,
            self.name.javaHashCode(),
            blocks,
        ]
        .into_iter()
        .fold(1, combine)
    }

    fn score(&self) -> f64 {
        // Dividing by a common positive average preserves the ordering.
        // Keep the original comparison loop for negative sizes, wrapped
        // totals and every zero, NaN or sentinel case.
        let (mut total, mut largest, mut signs) = (0_i64, 0_i64, 0_i64);
        for block in &self.blocks {
            let size = block.getSize();
            total = total.wrapping_add(size);
            largest = largest.max(size);
            signs |= size;
        }
        let average = total as f64 / f64::from(self.features);
        if signs >= 0 && self.features > 0 && total > 0 {
            return largest as f64 / average;
        }
        let mut best = -1.0;
        for block in &self.blocks {
            let n = block.getSize() as f64 / average;
            if best == -1.0 || n > best {
                best = n;
            }
        }
        best
    }

    fn merged(&self) -> io::Result<Self> {
        if self.blocks.is_empty() {
            return Err(io::Error::other(format!(
                "Block iterator cannot be empty at the start for {}",
                self.name
            )));
        }
        let mut result = Self::withBinWidth(&self.name, self.bin_width.wrapping_mul(2));
        result.features = self.features;
        result.longest_feature = self.longest_feature;
        result.blocks.reserve(self.blocks.len().div_ceil(2));
        for pair in self.blocks.chunks(2) {
            let size = pair[0]
                .getSize()
                .wrapping_add(pair.get(1).map_or(0, Block::getSize));
            result.addBlock(Block::new(pair[0].getStartPosition(), size));
        }
        Ok(result)
    }

    /// Keep the last acceptable index before a merge crosses a density or
    /// width limit. The final single-block candidate is never preferred.
    pub fn optimize(&self, threshold: f64) -> io::Result<Self> {
        self.optimizeWithLimits(threshold, LinearIndex::MAX_BIN_WIDTH_FOR_OCCUPIED_CHR_INDEX)
    }

    /// Apply the Java width guard only to chromosomes with multiple features.
    pub fn optimizeWithLimits(&self, threshold: f64, occupied_limit: i64) -> io::Result<Self> {
        self.require_blocks()?;
        // Do not clone the largest block table just to merge it away.
        // If the initial table wins, return an independent owned copy.
        let mut current = Cow::Borrowed(self);
        let mut previous = None;
        for _ in 0..=30 {
            if current.score() > threshold
                || current.blocks.len() == 1
                || !(0..=MAX_BIN_WIDTH).contains(&current.bin_width)
                || (occupied_limit != 0
                    && current.features > 1
                    && i64::from(current.bin_width) > occupied_limit)
            {
                return Ok(previous.unwrap_or(current).into_owned());
            }
            let next = current.merged()?;
            previous = Some(current);
            current = Cow::Owned(next);
        }
        Err(io::Error::other("Too many iterations"))
    }
}

impl PartialEq for LinearChrIndex {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.bin_width == other.bin_width
            && self.longest_feature == other.longest_feature
            && self.features == other.features
            && self.blocks_initialized == other.blocks_initialized
            && self.blocks == other.blocks
    }
}
impl Eq for LinearChrIndex {}

impl ChrIndex for LinearChrIndex {
    const INDEX_TYPE: IndexType = IndexType::LINEAR;
    const CLASS_NAME: &'static str = "htsjdk.tribble.index.linear.LinearIndex$ChrIndex";

    fn getName(&self) -> &str {
        &self.name
    }

    fn isCurrentVersion(&self) -> bool {
        !self.old_v3
    }

    fn getAllBlocks(&self) -> Option<&[Block]> {
        self.blocks_initialized.then_some(self.blocks.as_slice())
    }

    fn getBlocks(&self, start: i32, end: i32) -> io::Result<Vec<Block>> {
        self.require_blocks()?;
        if self.blocks.is_empty() {
            return Ok(Vec::new());
        }
        if self.bin_width == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "/ by zero"));
        }
        let adjusted = start.wrapping_sub(self.longest_feature).max(0);
        let first = adjusted.wrapping_div(self.bin_width);
        if first >= self.getNBlocks() {
            return Ok(Vec::new());
        }
        let last = end
            .wrapping_sub(1)
            .wrapping_div(self.bin_width)
            .min(self.getNBlocks() - 1);
        let block = |i: i32| {
            self.blocks.get(i as usize).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Index {i} out of bounds for length {}", self.blocks.len()),
                )
            })
        };
        let start_position = block(first)?.getStartPosition();
        let size = block(last)?.getEndPosition().wrapping_sub(start_position);
        if size == 0 {
            Ok(Vec::new())
        } else {
            Ok(vec![Block::new(start_position, size)])
        }
    }

    fn write<W: Write>(&self, output: &mut LittleEndianOutputStream<W>) -> io::Result<()> {
        output.writeString(&self.name)?;
        output.writeInt(self.bin_width)?;
        self.require_blocks()?;
        output.writeInt(self.getNBlocks())?;
        output.writeInt(self.longest_feature)?;
        output.writeInt(0)?;
        output.writeInt(self.features)?;
        for block in &self.blocks {
            output.writeLong(block.getStartPosition())?;
        }
        output.writeLong(self.blocks.last().map_or(0, Block::getEndPosition))
    }

    fn read<R: Read>(&mut self, input: &mut LittleEndianInputStream<R>) -> io::Result<()> {
        self.name = input.readString()?;
        self.bin_width = input.readInt()?;
        let count = input.readInt()?;
        self.longest_feature = input.readInt()?;
        self.old_v3 = input.readInt()? > 0;
        self.features = input.readInt()?;
        if count < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Illegal Capacity: {count}"),
            ));
        }
        self.blocks_initialized = true;
        self.blocks.clear();
        let mut position = input.readLong()?;
        for _ in 0..count {
            let next = input.readLong()?;
            self.blocks
                .push(Block::new(position, next.wrapping_sub(position)));
            position = next;
        }
        Ok(())
    }
}
