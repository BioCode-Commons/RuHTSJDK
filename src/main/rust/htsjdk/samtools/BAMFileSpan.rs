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

//! A collection of half-open regions in a BAM file.
#![allow(non_snake_case)]

use super::{BAMIndexError, Chunk, SAMFileSpan};
use std::fmt;

#[derive(Clone, Debug, Default)]
pub struct BAMFileSpan {
    chunks: Vec<Chunk>,
}

impl BAMFileSpan {
    /// Java `BAMFileSpan()`.
    pub fn new() -> Self {
        Self::default()
    }
    /// Java `BAMFileSpan(Chunk)`.
    pub fn fromChunk(chunk: Chunk) -> Self {
        Self {
            chunks: vec![chunk],
        }
    }
    /// Java `BAMFileSpan(List<Chunk>)`. Order is checked at traversal time.
    pub fn fromChunks(chunks: Vec<Chunk>) -> Self {
        Self { chunks }
    }

    pub fn isEmpty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn removeContentsBefore(&self, span: Option<&Self>) -> Result<Self, String> {
        let Some(first) = span.and_then(|s| s.chunks.first()) else {
            return Ok(self.clone());
        };
        self.validateSorted()?;
        let start = first.getChunkStart();
        let chunks = self
            .chunks
            .iter()
            .filter(|c| c.getChunkEnd() > start)
            .map(|c| Chunk::new(start.max(c.getChunkStart()), c.getChunkEnd()))
            .collect();
        Ok(Self::fromChunks(chunks))
    }

    pub fn removeContentsAfter(&self, span: Option<&Self>) -> Result<Self, String> {
        let Some(last) = span.and_then(|s| s.chunks.last()) else {
            return Ok(self.clone());
        };
        self.validateSorted()?;
        let end = last.getChunkEnd();
        let chunks = self
            .chunks
            .iter()
            .filter(|c| c.getChunkStart() < end)
            .map(|c| Chunk::new(c.getChunkStart(), end.min(c.getChunkEnd())))
            .collect();
        Ok(Self::fromChunks(chunks))
    }

    pub fn getContentsFollowing(&self) -> Result<Self, String> {
        let last = self
            .chunks
            .last()
            .ok_or("Unable to get the file pointer following this one: no data present.")?;
        self.validateSorted()?;
        Ok(Self::fromChunk(Chunk::new(last.getChunkEnd(), i64::MAX)))
    }

    /// Java `add(Chunk)`.
    pub fn add(&mut self, chunk: Chunk) {
        self.chunks.push(chunk)
    }
    /// Java `add(BAMFileSpan)`.
    pub fn addSpan(&mut self, span: &Self) {
        self.chunks.extend_from_slice(&span.chunks)
    }

    /// Flatten to alternating start and end offsets. An empty span returns None.
    pub fn toCoordinateArray(&self) -> Option<Vec<i64>> {
        if self.isEmpty() {
            return None;
        }
        Some(
            self.chunks
                .iter()
                .flat_map(|c| [c.getChunkStart(), c.getChunkEnd()])
                .collect(),
        )
    }

    pub fn getFirstOffset(&self) -> i64 {
        self.chunks.first().map_or(0, Chunk::getChunkStart)
    }
    pub fn getChunks(&self) -> &[Chunk] {
        &self.chunks
    }

    pub fn getSingleChunk(&self) -> Result<&Chunk, String> {
        match self.chunks.as_slice() {
            [chunk] => Ok(chunk),
            _ => Err(format!(
                "Expecting a single chunk for span. Found {}",
                self.chunks.len()
            )),
        }
    }

    pub fn toChunkList(coordinates: &[i64]) -> Result<Self, String> {
        let (pairs, remainder) = coordinates.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err("Data supplied does not appear to be in coordinate array format.".into());
        }
        let span = Self::fromChunks(
            pairs
                .iter()
                .map(|&[start, end]| Chunk::new(start, end))
                .collect(),
        );
        span.validateSorted()?;
        Ok(span)
    }

    fn validateSorted(&self) -> Result<(), String> {
        for pair in self.chunks.windows(2) {
            if pair[1].getChunkStart() < pair[0].getChunkEnd() {
                return Err(format!(
                    "Chunk list is unsorted; chunk {} is before chunk {}",
                    pair[0], pair[1]
                ));
            }
        }
        Ok(())
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    /// Merge all present spans. In HTSJDK the leading chunk of a coalesced run
    /// is extended in the input span too. The result owns the merged values.
    pub fn merge(spans: &mut [Option<Self>]) -> Result<Self, BAMIndexError> {
        let chunks: Vec<_> = spans
            .iter_mut()
            .flatten()
            .flat_map(|s| s.chunks.iter_mut())
            .collect();
        let order = Chunk::sorted_order(&chunks)?;
        let mut chunks = Vec::from_iter(chunks.into_iter().map(Some));
        let sorted = order.into_iter().filter_map(|index| chunks[index].take());
        Ok(Self::fromChunks(Chunk::coalesce(sorted, 0)))
    }
}

impl SAMFileSpan for BAMFileSpan {
    fn isEmpty(&self) -> bool {
        BAMFileSpan::isEmpty(self)
    }
    fn getContentsFollowing(&self) -> Result<Self, String> {
        BAMFileSpan::getContentsFollowing(self)
    }
    fn removeContentsBefore(&self, span: Option<&Self>) -> Result<Self, String> {
        BAMFileSpan::removeContentsBefore(self, span)
    }
}

impl fmt::Display for BAMFileSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, chunk) in self.chunks.iter().enumerate() {
            if i > 0 {
                f.write_str(";")?;
            }
            write!(f, "{chunk}")?;
        }
        Ok(())
    }
}
