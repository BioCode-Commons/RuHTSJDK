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

//! BAM index bins distinguish a loaded chunk list from an active index builder.
#![allow(non_snake_case)]

use super::{util::BlockCompressedFilePointerUtil as Pointer, Chunk};
use std::hash::{Hash, Hasher};

// A Java builder can point into the current list or retain an independent
// chunk, even when those two chunks have identical coordinates.
#[derive(Clone, Debug)]
enum LastChunk {
    InList(usize),
    Detached(Chunk),
}

#[derive(Clone, Debug)]
pub struct Bin {
    reference_sequence: i32,
    bin_number: i32,
    chunks: Option<Vec<Chunk>>,
    last_chunk: Option<LastChunk>,
}

impl Bin {
    pub const fn new(reference_sequence: i32, bin_number: i32) -> Self {
        Self {
            reference_sequence,
            bin_number,
            chunks: None,
            last_chunk: None,
        }
    }
    pub const fn getReferenceSequence(&self) -> i32 {
        self.reference_sequence
    }
    pub const fn getBinNumber(&self) -> i32 {
        self.bin_number
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub const fn hashCode(&self) -> i32 {
        self.reference_sequence ^ self.bin_number
    }

    /// A present empty list counts as initialized, as in the Java class.
    pub const fn containsChunks(&self) -> bool {
        self.chunks.is_some()
    }

    /// Return the wrapped difference of the first unequal identifiers.
    pub fn compareTo(&self, other: &Self) -> i32 {
        if self.reference_sequence != other.reference_sequence {
            self.reference_sequence
                .wrapping_sub(other.reference_sequence)
        } else {
            self.bin_number.wrapping_sub(other.bin_number)
        }
    }

    pub fn addInitialChunk(&mut self, chunk: Chunk) {
        self.chunks = Some(vec![chunk]);
        self.last_chunk = Some(LastChunk::InList(0));
    }

    /// Coalescing during index construction checks BGZF addresses and replaces
    /// the previous end outright. Loaded index bins need a builder tail first.
    pub fn addChunk(&mut self, chunk: Chunk) -> Result<(), String> {
        if !self.containsChunks() {
            self.addInitialChunk(chunk);
            return Ok(());
        }
        let last = self
            .getLastChunkMut()
            .ok_or("Bin has no last chunk for index building")?;
        if Pointer::areInSameOrAdjacentBlocks(last.getChunkEnd(), chunk.getChunkStart()) {
            last.setChunkEnd(chunk.getChunkEnd());
        } else if let Some(chunks) = &mut self.chunks {
            chunks.push(chunk);
            self.last_chunk = Some(LastChunk::InList(chunks.len() - 1));
        }
        Ok(())
    }

    pub(super) fn relocate(&mut self, locate: impl Fn(i64) -> i64) {
        let detached = match &mut self.last_chunk {
            Some(LastChunk::Detached(chunk)) => Some(chunk),
            _ => None,
        };
        for chunk in self.chunks.iter_mut().flatten().chain(detached) {
            chunk.setChunkStart(locate(chunk.getChunkStart()));
            chunk.setChunkEnd(locate(chunk.getChunkEnd()));
        }
    }

    /// Replacing the list leaves the builder pointing at its previous chunk.
    /// Preserve its value independently before dropping the old storage.
    pub fn setChunkList(&mut self, list: Option<Vec<Chunk>>) {
        self.last_chunk = self.getLastChunk().copied().map(LastChunk::Detached);
        self.chunks = list;
    }

    pub fn getChunkList(&self) -> &[Chunk] {
        self.chunks.as_deref().unwrap_or_default()
    }

    /// Edit chunk coordinates in place. The builder stays bound to its selected
    /// slot. Use setChunkList to replace the list or change its length.
    pub fn getChunkListMut(&mut self) -> &mut [Chunk] {
        self.chunks.as_deref_mut().unwrap_or_default()
    }

    /// Set an independent builder chunk, or clear it. To refer to an existing
    /// list element, use setLastChunkFromList instead.
    pub fn setLastChunk(&mut self, chunk: Option<Chunk>) {
        self.last_chunk = chunk.map(LastChunk::Detached);
    }

    /// Bind the builder to a specific list element, preserving object identity
    /// even when several chunks have the same coordinates.
    pub fn setLastChunkFromList(&mut self, index: usize) -> Result<(), String> {
        let len = self.getChunkList().len();
        if index >= len {
            return Err(format!("Index {index} out of bounds for length {len}"));
        }
        self.last_chunk = Some(LastChunk::InList(index));
        Ok(())
    }

    pub fn getLastChunk(&self) -> Option<&Chunk> {
        match self.last_chunk.as_ref()? {
            LastChunk::InList(index) => self.getChunkList().get(*index),
            LastChunk::Detached(chunk) => Some(chunk),
        }
    }

    pub fn getLastChunkMut(&mut self) -> Option<&mut Chunk> {
        match self.last_chunk.as_mut()? {
            LastChunk::InList(index) => self.chunks.as_mut()?.get_mut(*index),
            LastChunk::Detached(chunk) => Some(chunk),
        }
    }

    /// Shift every compressed block address and initialize the new builder tail.
    pub fn shift(&self, offset: i64) -> Result<Self, String> {
        let chunks = self
            .getChunkList()
            .iter()
            .map(|c| c.shift(offset))
            .collect::<Result<Vec<_>, _>>()?;
        let last = chunks
            .len()
            .checked_sub(1)
            .ok_or("Index -1 out of bounds for length 0")?;
        let mut bin = Self::new(self.reference_sequence, self.bin_number);
        bin.setChunkList(Some(chunks));
        bin.setLastChunkFromList(last)?;
        Ok(bin)
    }
}

/// Bin identity depends only on the reference and bin numbers.
impl PartialEq for Bin {
    fn eq(&self, other: &Self) -> bool {
        self.reference_sequence == other.reference_sequence && self.bin_number == other.bin_number
    }
}
impl Eq for Bin {}
impl Hash for Bin {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.reference_sequence.hash(state);
        self.bin_number.hash(state);
    }
}
