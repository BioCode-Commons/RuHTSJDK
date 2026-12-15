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

//! Keep the last reference's complete BAI content in memory. A missing
//! reference is cached too, and counts as a hit on the next lookup.
#![allow(non_snake_case)]
use super::{
    seekablestream::SeekableStream, AbstractBAMFileIndex as Base, BAMFileSpan, BAMIndex,
    BAMIndexContent, BAMIndexError, BAMIndexMetaData, Bin, BinList, BrowseableBAMIndex, Chunk,
    GenomicIndexUtil, SAMSequenceDictionary,
};
use std::{
    ops::{Deref, DerefMut},
    path::Path,
};

type Result<T> = std::result::Result<T, BAMIndexError>;

pub struct CachingBAMFileIndex<'a> {
    index: Base<'a>,
    reference: Option<i32>,
    last: Option<BAMIndexContent>,
    hits: i64,
    misses: i64,
}
impl<'a> Deref for CachingBAMFileIndex<'a> {
    type Target = Base<'a>;
    fn deref(&self) -> &Self::Target {
        &self.index
    }
}
impl DerefMut for CachingBAMFileIndex<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.index
    }
}

impl<'a> CachingBAMFileIndex<'a> {
    fn fromBase(index: Base<'a>) -> Self {
        Self {
            index,
            reference: None,
            last: None,
            hits: 0,
            misses: 0,
        }
    }
    pub fn new(path: impl AsRef<Path>, dictionary: Option<&SAMSequenceDictionary>) -> Result<Self> {
        Self::withMemoryMapping(path, dictionary, true)
    }
    pub fn withMemoryMapping(
        path: impl AsRef<Path>,
        dictionary: Option<&SAMSequenceDictionary>,
        useMemoryMapping: bool,
    ) -> Result<Self> {
        Ok(Self::fromBase(Base::withMemoryMapping(
            path,
            dictionary,
            useMemoryMapping,
        )?))
    }
    pub fn fromSeekable(
        stream: impl SeekableStream + 'a,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        Ok(Self::fromBase(Base::fromSeekable(stream, dictionary)?))
    }
    pub fn getQueryResults(&mut self, referenceIndex: i32) -> Result<Option<&BAMIndexContent>> {
        if self.reference == Some(referenceIndex) {
            self.hits = self.hits.wrapping_add(1);
        } else {
            let next = self.index.query(referenceIndex, 1, -1)?;
            self.misses = self.misses.wrapping_add(1);
            self.reference = Some(referenceIndex);
            self.last = next;
        }
        Ok(self.last.as_ref())
    }
    pub fn getCacheHits(&self) -> i64 {
        self.hits
    }
    pub fn getCacheMisses(&self) -> i64 {
        self.misses
    }
    pub fn getSpanOverlapping(
        &mut self,
        referenceIndex: i32,
        startPos: i32,
        endPos: i32,
    ) -> Result<Option<BAMFileSpan>> {
        let Some(content) = self.getQueryResults(referenceIndex)? else {
            return Ok(None);
        };
        Ok(content
            .getChunksOverlapping(startPos, endPos)
            .map_err(BAMIndexError::Index)?
            .map(BAMFileSpan::fromChunks))
    }
    pub fn getBinsOverlapping(
        &self,
        referenceIndex: i32,
        startPos: i32,
        endPos: i32,
    ) -> Option<BinList> {
        GenomicIndexUtil::regionToBins(startPos, endPos)
            .map(|region| BinList::new(referenceIndex, region))
    }
    /// Combine the selected bin with all of its ancestors, excluding
    /// descendants, then trim to the linear-index lower bound.
    pub fn getSpanOverlappingBin(&mut self, bin: Option<&Bin>) -> Result<Option<BAMFileSpan>> {
        let Some(bin) = bin else { return Ok(None) };
        let Some(content) = self.getQueryResults(bin.getReferenceSequence())? else {
            return Ok(None);
        };
        let level = Base::binLevel(bin)?;
        let start = Base::binBounds(bin)?.0;
        let mut chunks = Vec::new();
        let mut add = |number| -> Result<()> {
            if let Some(b) = content
                .getBins()
                .getBin(number)
                .map_err(BAMIndexError::Index)?
            {
                chunks.extend_from_slice(b.getChunkList());
            }
            Ok(())
        };
        add(bin.getBinNumber())?;
        for ancestor in (0..level).rev() {
            let first = Base::getFirstBinInLevel(ancestor)?;
            let width = GenomicIndexUtil::BIN_GENOMIC_SPAN / Base::levelSize(ancestor)?;
            add(first + start / width)?;
        }
        let minimum = content
            .getLinearIndex()
            .getMinimumOffset(start)
            .map_err(BAMIndexError::Index)?;
        Ok(Some(BAMFileSpan::fromChunks(Chunk::optimizeChunkList(
            &mut chunks,
            minimum,
        ))))
    }
}
impl BAMIndex for CachingBAMFileIndex<'_> {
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
impl BrowseableBAMIndex for CachingBAMFileIndex<'_> {
    fn getLevelSize(&self, levelNumber: i32) -> Result<i32> {
        self.index.getLevelSize(levelNumber)
    }
    fn getLevelForBin(&self, bin: &Bin) -> Result<i32> {
        self.index.getLevelForBin(bin)
    }
    fn getFirstLocusInBin(&self, bin: &Bin) -> Result<i32> {
        self.index.getFirstLocusInBin(bin)
    }
    fn getLastLocusInBin(&self, bin: &Bin) -> Result<i32> {
        self.index.getLastLocusInBin(bin)
    }
    fn getBinsOverlapping(
        &self,
        referenceIndex: i32,
        startPos: i32,
        endPos: i32,
    ) -> Option<BinList> {
        Self::getBinsOverlapping(self, referenceIndex, startPos, endPos)
    }
    fn getSpanOverlappingBin(&mut self, bin: Option<&Bin>) -> Result<Option<BAMFileSpan>> {
        Self::getSpanOverlappingBin(self, bin)
    }
}
