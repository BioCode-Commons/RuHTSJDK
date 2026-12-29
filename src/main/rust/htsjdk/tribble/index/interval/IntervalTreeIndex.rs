/*
 * Copyright (c) 2007-2010 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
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

//! Interval-backed Tribble index and its little-endian chromosome codec.
#![allow(non_snake_case)]

use super::{Interval, IntervalTree};
use crate::htsjdk::tribble::{
    index::{AbstractIndex, Block, ChrIndex, IndexType},
    util::{LittleEndianInputStream, LittleEndianOutputStream},
};
use java_behavior::object_sort::{sort_by, SortFailure};
use std::{
    convert::Infallible,
    io::{self, Read, Write},
    sync::{Arc, Mutex, MutexGuard},
};

pub type IntervalTreeIndex = AbstractIndex<IntervalChrIndex>;

impl AbstractIndex<IntervalChrIndex> {
    pub fn insert(&mut self, chr: &str, interval: Interval) {
        if let Some(index) = self.getChrIndexMut(chr) {
            index.insert(interval);
        } else {
            let mut index = IntervalChrIndex::withName(chr);
            index.insert(interval);
            self.putChrIndex(index);
        }
    }

    pub fn setChrIndex(&mut self, indices: impl IntoIterator<Item = IntervalChrIndex>) {
        for index in indices {
            self.putChrIndex(index);
        }
    }

    pub fn printTree(&self) -> io::Result<()> {
        self.printTreeTo(io::stdout().lock())
    }

    pub fn printTreeTo(&self, mut output: impl Write) -> io::Result<()> {
        for chr in self.getChrIndices() {
            writeln!(output, "{}:", chr.getName())?;
            chr.printTreeTo(&mut output)?;
            writeln!(output)?;
        }
        Ok(())
    }
}

/// The nested IntervalTreeIndex.ChrIndex. A creator and its finalized index
/// share the same trees. Querying a range can update their stored blocks.
#[derive(Clone, Debug, Default)]
pub struct IntervalChrIndex {
    name: String,
    tree: Arc<Mutex<IntervalTree>>,
}

impl PartialEq for IntervalChrIndex {
    // The Java chromosome class inherits Object.equals.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.tree, &other.tree)
    }
}

impl IntervalChrIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn withName(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    fn tree(&self) -> MutexGuard<'_, IntervalTree> {
        self.tree
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn insert(&mut self, interval: Interval) {
        self.tree().insert(interval);
    }

    pub fn printTree(&self) -> io::Result<()> {
        self.printTreeTo(io::stdout().lock())
    }

    pub fn printTreeTo(&self, mut output: impl Write) -> io::Result<()> {
        let text = self.tree().toString();
        writeln!(output, "{text}")
    }

    fn missing_block() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, "Interval has no file block")
    }
}

impl ChrIndex for IntervalChrIndex {
    const INDEX_TYPE: IndexType = IndexType::INTERVAL_TREE;
    const CLASS_NAME: &'static str = "htsjdk.tribble.index.interval.IntervalTreeIndex$ChrIndex";

    fn getName(&self) -> &str {
        &self.name
    }

    fn getAllBlocks(&self) -> Option<&[Block]> {
        None
    }

    /// Returns owned block values. Consolidation also modifies the original
    /// leading block, which affects later queries and serialized sizes.
    fn getBlocks(&self, start: i32, end: i32) -> io::Result<Vec<Block>> {
        let mut tree = self.tree();
        let mut hits = tree.overlapping_nodes(&Interval::new(start, end));
        if hits.is_empty() {
            return Ok(Vec::new());
        }
        if hits
            .iter()
            .any(|&id| tree.interval(id).getBlock().is_none())
        {
            return Err(Self::missing_block());
        }
        // The comparator of HTSJDK calls each of two blocks with one start the smaller one, and
        // blocks one byte apart equal. So the order comes from the steps of Java's sort, which
        // may also fail.
        let start = |id| tree.interval(id).getBlock().unwrap().getStartPosition();
        let sorted = sort_by(&mut hits, |&a, &b| {
            Ok::<_, Infallible>(match start(a).wrapping_sub(start(b)) {
                ..=0 => -1,
                1 => 0,
                _ => 1,
            })
        });
        match sorted {
            Ok(()) => {}
            Err(SortFailure::IllegalArgument(message)) => {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
            }
            Err(SortFailure::Comparison(never)) => match never {},
        }

        let mut merged = Vec::new();
        let mut last = hits[0];
        let mut block = *tree.interval(last).getBlock().unwrap();
        for &id in &hits[1..] {
            let next = *tree.interval(id).getBlock().unwrap();
            if next.getStartPosition() < block.getEndPosition().wrapping_add(1000) {
                block
                    .setEndPosition(next.getEndPosition())
                    .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
                *tree.block_mut(last).unwrap() = block;
            } else {
                merged.push(block);
                last = id;
                block = next;
            }
        }
        merged.push(block);
        Ok(merged)
    }

    fn write<W: Write>(&self, output: &mut LittleEndianOutputStream<W>) -> io::Result<()> {
        output.writeString(&self.name)?;
        // Release the tree lock before invoking a caller-provided writer.
        let intervals: Vec<_> = self.tree().getIntervals().into_iter().cloned().collect();
        output.writeInt(intervals.len() as i32)?;
        for interval in intervals {
            output.writeInt(interval.start)?;
            output.writeInt(interval.end)?;
            let block = interval.getBlock().ok_or_else(Self::missing_block)?;
            output.writeLong(block.getStartPosition())?;
            output.writeInt(block.getSize() as i32)?;
        }
        Ok(())
    }

    fn read<R: Read>(&mut self, input: &mut LittleEndianInputStream<R>) -> io::Result<()> {
        self.tree = Arc::default();
        self.name = input.readString()?;
        let count = input.readInt()?;
        for _ in 0..count {
            let start = input.readInt()?;
            let end = input.readInt()?;
            let position = input.readLong()?;
            let size = i64::from(input.readInt()?);
            self.insert(Interval::withBlock(start, end, Block::new(position, size)));
        }
        Ok(())
    }
}
