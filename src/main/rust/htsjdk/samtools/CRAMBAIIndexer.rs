/*******************************************************************************
 * Copyright 2013 EMBL-EBI
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *   http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 ******************************************************************************/

/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sub-license, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NON-INFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Generate BAI from CRAM containers or translated CRAI entries. A virtual
//! pointer combines the container byte offset and the slice landmark index.
#![allow(non_snake_case)]
use super::{
    cram::{
        structure::{CompressorCache, Container},
        BAIEntry,
    },
    cram_indexer::{read_container, read_headers, sam_error},
    sam_sequence_dictionary::IndexLengths,
    seekablestream::SeekableStream,
    util::{Log, ProgressLogger},
    AbstractBAMFileIndex, BAMIndexContent, BAMIndexMetaData, Bin, BinaryBAMIndexWriter,
    BinningIndexContentBinList, CRAMIndexer, Chunk, GenomicIndexUtil, LinearIndex, SAMException,
    SAMFileHeader, SortOrder, ValidationStringency,
};
use std::{
    io::{self, ErrorKind, Write},
    path::Path,
};

pub struct CRAMBAIIndexer<'a> {
    writer: BinaryBAMIndexWriter<'a>,
    cache: CompressorCache,
    lengths: IndexLengths,
    bin_limit: Option<i32>,
    current: i32,
    bins: Vec<Option<Box<Bin>>>,
    seen: i32,
    linear: Vec<i64>,
    largest: i32,
    stats: BAMIndexMetaData,
}

fn bounds(index: i32, length: i32) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        format!("Index {index} out of bounds for length {length}"),
    )
}

impl<'a> CRAMBAIIndexer<'a> {
    pub fn new(output: impl Write + 'a, header: &SAMFileHeader) -> io::Result<Self> {
        Self::check_stream_header(header)?;
        let writer = BinaryBAMIndexWriter::new(header.getSequenceDictionary().size(), output)
            .map_err(sam_error)?;
        Ok(Self::with_writer(writer, header))
    }

    /// Use for an output such as ByteArrayOutputStream whose close does
    /// not release the underlying storage. Each finish still flushes it.
    pub fn fromReusableStream(
        output: &'a mut impl Write,
        header: &SAMFileHeader,
    ) -> io::Result<Self> {
        Self::check_stream_header(header)?;
        let writer =
            BinaryBAMIndexWriter::fromReusableStream(header.getSequenceDictionary().size(), output)
                .map_err(sam_error)?;
        Ok(Self::with_writer(writer, header))
    }

    fn check_stream_header(header: &SAMFileHeader) -> io::Result<()> {
        if header.getSortOrder() != SortOrder::coordinate {
            // The public stream constructor has this spelling upstream.
            return Err(sam_error(SAMException::withMessage(
                "CRAM file mut be coordinate-sorted for indexing.",
            )));
        }
        Ok(())
    }

    fn with_writer(writer: BinaryBAMIndexWriter<'a>, header: &SAMFileHeader) -> Self {
        Self {
            writer,
            lengths: header.getSequenceDictionary().index_lengths(),
            bin_limit: None,
            cache: CompressorCache::new(),
            current: 0,
            bins: Vec::new(),
            seen: 0,
            linear: vec![0; LinearIndex::MAX_LINEAR_INDEX_SIZE as usize],
            largest: -1,
            stats: BAMIndexMetaData::new(),
        }
    }

    pub fn processContainer(
        &mut self,
        container: &Container,
        _stringency: ValidationStringency,
    ) -> io::Result<()> {
        for entry in container.getBAIEntries(&mut self.cache)? {
            self.processBAIEntry(&entry)?;
        }
        Ok(())
    }

    pub fn processBAIEntry(&mut self, entry: &BAIEntry) -> io::Result<()> {
        let context = entry.getReferenceContext();
        if context.isMultiRef() {
            return Err(sam_error(SAMException::withMessage(
                "Expecting a single reference or unmapped slice.",
            )));
        }
        if context.isMappedSingleRef() {
            let reference = context.getReferenceContextID();
            self.advanceToReference(reference)?;
            if reference != self.current {
                return Err(sam_error(SAMException::withMessage(format!(
                    "Unexpected reference {reference} when constructing index for reference {} for slice",self.current
                ))));
            }
        }
        self.recordBAIEntryIndexMetadata(entry);
        if context.isMappedSingleRef() {
            self.record_mapped(entry)?;
        }
        Ok(())
    }

    fn recordBAIEntryIndexMetadata(&mut self, entry: &BAIEntry) {
        self.stats.recordBAIEntry(entry);
    }
    fn computeIndexingBin(entry: &BAIEntry) -> i32 {
        let first = entry.getAlignmentStart().wrapping_sub(1);
        let mut past = entry
            .getAlignmentStart()
            .wrapping_add(entry.getAlignmentSpan())
            .wrapping_sub(1);
        if past <= first {
            past = first.wrapping_add(1);
        }
        GenomicIndexUtil::regionToBin(first, past)
    }
    fn record_mapped(&mut self, entry: &BAIEntry) -> io::Result<()> {
        let start = entry.getAlignmentStart();
        let end = start.wrapping_add(entry.getAlignmentSpan());
        let number = Self::computeIndexingBin(entry);
        // Java allocates this reference's bin array once, before its first
        // bounds check. Later header edits cannot resize an allocated array.
        let limit = *self.bin_limit.get_or_insert_with(|| {
            self.lengths
                .get(self.current)
                .map(AbstractBAMFileIndex::getMaxBinNumberForSequenceLength)
                .unwrap_or(GenomicIndexUtil::MAX_BINS)
                + 1
        });
        if limit < 0 {
            return Err(io::Error::new(ErrorKind::InvalidInput, limit.to_string()));
        }
        if number < 0 || number >= limit {
            return Err(bounds(number, limit));
        }
        // Allocate only the used prefix of the bin array, after applying the
        // same bounds check as a fully sized reference-specific array.
        let i = number as usize;
        if self.bins.len() <= i {
            self.bins.resize_with(i + 1, || None);
        }
        if self.bins[i].is_none() {
            self.seen += 1;
        }
        let bin = self.bins[i].get_or_insert_with(|| Box::new(Bin::new(self.current, number)));
        let offset =
            (entry.getContainerStartByteOffset() << 16) | i64::from(entry.getLandmarkIndex());
        bin.addChunk(Chunk::new(offset, offset.wrapping_add(1)))
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;

        // The linear index includes start + span, even on a 16 KiB boundary.
        let (lo, hi) = if end == 0 {
            let w = LinearIndex::convertToLinearIndexOffset(start.wrapping_sub(1));
            (w, w)
        } else {
            (
                LinearIndex::convertToLinearIndexOffset(start),
                LinearIndex::convertToLinearIndexOffset(end),
            )
        };
        self.largest = self.largest.max(hi);
        for window in lo..=hi {
            let slot = self
                .linear
                .get_mut(window as usize)
                .ok_or_else(|| bounds(window, LinearIndex::MAX_LINEAR_INDEX_SIZE))?;
            if *slot == 0 || offset < *slot {
                *slot = offset;
            }
        }
        Ok(())
    }

    fn advanceToReference(&mut self, next: i32) -> io::Result<()> {
        while self.current < next {
            let content = self.processCurrentReference()?;
            self.writer
                .writeReference(content.as_ref())
                .map_err(sam_error)?;
            self.current += 1;
            self.startNewReference();
        }
        Ok(())
    }
    fn processCurrentReference(&mut self) -> io::Result<Option<BAMIndexContent>> {
        if self.seen == 0 {
            return Ok(None);
        }
        if self.largest >= LinearIndex::MAX_LINEAR_INDEX_SIZE {
            return Err(bounds(
                LinearIndex::MAX_LINEAR_INDEX_SIZE,
                LinearIndex::MAX_LINEAR_INDEX_SIZE,
            ));
        }
        let mut previous = 0;
        let used = &mut self.linear[..(self.largest + 1) as usize];
        for offset in used.iter_mut() {
            if *offset == 0 {
                *offset = previous;
            } else {
                previous = *offset;
            }
        }
        let linear = LinearIndex::new(self.current, 0, used.to_vec());
        // Transfer the sparse slots directly. Building the same
        // pointer array again would copy all the unused slots.
        let bins =
            BinningIndexContentBinList::from_sparse(std::mem::take(&mut self.bins), self.seen);
        let content = BAMIndexContent::new(self.current, bins, self.stats, linear);
        Ok(Some(content))
    }
    fn getNoCoordinateRecordCount(&self) -> i64 {
        self.stats.getNoCoordinateRecordCount()
    }
    fn startNewReference(&mut self) {
        if self.seen != 0 {
            self.linear[..(self.largest + 1) as usize].fill(0);
        }
        self.bin_limit = None;
        self.seen = 0;
        self.largest = -1;
        self.stats.newReference();
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.advanceToReference(self.writer.getNumberOfReferences())?;
        self.writer
            .writeNoCoordinateRecordCount(self.getNoCoordinateRecordCount())
            .map_err(sam_error)?;
        self.writer.close().map_err(sam_error)
    }

    pub fn createIndex(
        stream: &mut (impl SeekableStream + ?Sized),
        output: impl AsRef<Path>,
        log: Option<Log>,
        stringency: ValidationStringency,
    ) -> io::Result<()> {
        let (version, header) = read_headers(stream)?;
        let writer = BinaryBAMIndexWriter::fromFile(header.getSequenceDictionary().size(), output)
            .map_err(sam_error)?;
        let mut index = Self::with_writer(writer, &header);
        let mut progress = log.map(|log| {
            ProgressLogger::withNames(log, 1, "indexed", "slices").expect("positive frequency")
        });
        loop {
            let container = read_container(stream, &version)?;
            if container.isEOF() {
                break;
            }
            index.processContainer(&container, stringency)?;
            if let Some(progress) = progress.as_mut() {
                let alignment = container.getAlignmentContext();
                let context = alignment.getReferenceContext();
                let name = if context.isUnmappedUnplaced() {
                    Some("?")
                } else if context.isMultiRef() {
                    Some("???")
                } else {
                    header.getSequenceByIndex(context.getReferenceContextID()).ok_or_else(||
                        io::Error::new(ErrorKind::InvalidData,"Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceName()\" because the return value of \"htsjdk.samtools.SAMFileHeader.getSequence(int)\" is null")
                    )?.getSequenceName()
                };
                progress.recordPosition(name, alignment.getAlignmentStart());
            }
        }
        index.finish()
    }
}
impl CRAMIndexer for CRAMBAIIndexer<'_> {
    fn processContainer(
        &mut self,
        container: &Container,
        stringency: ValidationStringency,
    ) -> io::Result<()> {
        self.processContainer(container, stringency)
    }
    fn finish(&mut self) -> io::Result<()> {
        self.finish()
    }
}
