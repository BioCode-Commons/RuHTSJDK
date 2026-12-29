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

//! Read only the relevant chunk lists and linear windows on each query.
#![allow(non_snake_case)]
use super::{
    seekablestream::SeekableStream, AbstractBAMFileIndex, BAMFileSpan, BAMIndex, BAMIndexContent,
    BAMIndexError, BAMIndexMetaData, Chunk, SAMSequenceDictionary,
};
use std::{
    ops::{Deref, DerefMut},
    path::Path,
};

type Result<T> = std::result::Result<T, BAMIndexError>;

pub struct DiskBasedBAMFileIndex<'a> {
    index: AbstractBAMFileIndex<'a>,
}
impl<'a> Deref for DiskBasedBAMFileIndex<'a> {
    type Target = AbstractBAMFileIndex<'a>;
    fn deref(&self) -> &Self::Target {
        &self.index
    }
}
impl DerefMut for DiskBasedBAMFileIndex<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.index
    }
}

impl<'a> DiskBasedBAMFileIndex<'a> {
    pub fn new(path: impl AsRef<Path>, dictionary: Option<&SAMSequenceDictionary>) -> Result<Self> {
        Self::withMemoryMapping(path, dictionary, true)
    }
    pub fn withMemoryMapping(
        path: impl AsRef<Path>,
        dictionary: Option<&SAMSequenceDictionary>,
        useMemoryMapping: bool,
    ) -> Result<Self> {
        Ok(Self {
            index: AbstractBAMFileIndex::withMemoryMapping(path, dictionary, useMemoryMapping)?,
        })
    }
    pub fn fromSeekable(
        stream: impl SeekableStream + 'a,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        Ok(Self {
            index: AbstractBAMFileIndex::fromSeekable(stream, dictionary)?,
        })
    }
    // Equivalence: EQH-INDEX-WINDOW
    pub fn getSpanOverlapping(
        &mut self,
        referenceIndex: i32,
        startPos: i32,
        endPos: i32,
    ) -> Result<Option<BAMFileSpan>> {
        let Some(content) = self
            .index
            .read_content(referenceIndex, startPos, endPos, false)?
        else {
            return Ok(None);
        };
        let mut chunks = content.getAllChunks();
        let minimum = content
            .getLinearIndex()
            .getMinimumOffset(startPos)
            .map_err(BAMIndexError::Index)?;
        // The disk implementation returns an empty span for a valid region
        // without any chunks. The caching implementation returns None.
        Ok(Some(BAMFileSpan::fromChunks(Chunk::optimizeChunkList(
            &mut chunks,
            minimum,
        )?)))
    }
    pub fn getQueryResults(&self, _reference: i32) -> Result<Option<&BAMIndexContent>> {
        Err(BAMIndexError::Unsupported)
    }
}
impl BAMIndex for DiskBasedBAMFileIndex<'_> {
    fn getSpanOverlapping(
        &mut self,
        referenceIndex: i32,
        startPos: i32,
        endPos: i32,
    ) -> Result<Option<BAMFileSpan>> {
        Self::getSpanOverlapping(self, referenceIndex, startPos, endPos)
    }
    fn getStartOfLastLinearBin(&mut self) -> Result<i64> {
        self.index.getStartOfLastLinearBin()
    }
    fn getMetaData(&mut self, reference: i32) -> Result<Option<BAMIndexMetaData>> {
        self.index.getMetaData(reference)
    }
    fn close(&mut self) -> Result<()> {
        self.index.close()
    }
}
