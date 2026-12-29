/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! The two metadata chunks of a BAM index. The unplaced count belongs to
//! the entire file and survives a transition to the next reference.
#![allow(non_snake_case)]
use super::{
    cram::BAIEntry, util::BlockCompressedFilePointerUtil as Pointer, util::BlockGunzipper,
    BAMFileReader, BAMFileReaderError, BAMIndexError, Chunk, DefaultSAMRecordFactory, SAMException,
    SAMRecord, SharedBAMFileSpan, ValidationStringency,
};
use std::{
    io::{self, Write},
    path::Path,
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BAMIndexMetaData {
    unplaced: i64,
    first: i64,
    last: i64,
    aligned: i32,
    unaligned: i32,
}
impl Default for BAMIndexMetaData {
    fn default() -> Self {
        Self::new()
    }
}
impl BAMIndexMetaData {
    pub const fn new() -> Self {
        Self {
            unplaced: 0,
            first: -1,
            last: 0,
            aligned: 0,
            unaligned: 0,
        }
    }
    pub fn fromChunks(chunks: Option<&[Chunk]>) -> Result<Self, SAMException> {
        match chunks.unwrap_or_default() {
            [] => Ok(Self::new()),
            [span, counts] => Ok(Self {
                unplaced: 0,
                first: span.getChunkStart(),
                last: span.getChunkEnd(),
                aligned: counts.getChunkStart() as i32,
                unaligned: counts.getChunkEnd() as i32,
            }),
            other => Err(SAMException::withMessage(format!(
                "Unexpected number of metadata chunks {}",
                other.len()
            ))),
        }
    }
    /// Return one entry per indexed reference, reserving slot zero even
    /// for an index with no references. HTSJDK stores the file-wide count
    /// of reads without coordinates in this first entry only.
    pub fn getIndexStats(
        bam: &mut BAMFileReader<'_>,
    ) -> Result<Vec<Option<Self>>, BAMFileReaderError> {
        let count = bam.indexReferenceCount()?;
        if count < 0 {
            return Err(BAMIndexError::NegativeArraySize(count).into());
        }
        let index = bam.getIndex()?;
        let mut stats = Vec::new();
        for reference in 0..count {
            stats.push(index.getMetaData(reference)?);
        }
        if stats.is_empty() {
            stats.push(None);
        }
        let first = stats[0].get_or_insert_with(Self::new);
        if let Some(count) = bam.indexNoCoordinateCount()? {
            first.unplaced = count;
        }
        Ok(stats)
    }

    /// Print the alignment counts and the file-wide no-coordinate count
    /// using the index discovered beside the input BAM.
    pub fn printIndexStats(input: impl AsRef<Path>) -> Result<(), BAMFileReaderError> {
        Self::writeIndexStats(input, io::stdout().lock())
    }

    /// Write the same output to a caller-supplied stream.
    pub fn writeIndexStats(
        input: impl AsRef<Path>,
        mut output: impl Write,
    ) -> Result<(), BAMFileReaderError> {
        let input = input.as_ref();
        let mut bam = BAMFileReader::withOptions(
            input,
            None,
            false,
            ValidationStringency::SILENT,
            Arc::new(DefaultSAMRecordFactory::new()),
            BlockGunzipper::getDefaultInflaterFactory(),
        )
        .map_err(|error| match error {
            BAMFileReaderError::Io(ref io_error)
                if matches!(
                    io_error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                ) || error.className() == "java.io.IOException" =>
            {
                BAMFileReaderError::Sam("Exception in getting index statistics".into())
            }
            other => other,
        })?;
        if !bam.hasIndex() || bam.getIndexType()?.is_none() {
            return Err(BAMFileReaderError::Sam(format!(
                "No index for bam file {}",
                input.display()
            )));
        }
        let data = Self::getIndexStats(&mut bam)?;
        let header = bam.getFileHeader().ok_or_else(|| {
            BAMFileReaderError::Sam("Exception in getting index statistics".into())
        })?;
        for (i, sequence) in header
            .getSequenceDictionary()
            .getSequences()
            .iter()
            .enumerate()
        {
            write!(
                output,
                "{} length=\t{}",
                sequence.getSequenceName().unwrap_or("null"),
                sequence.getSequenceLength()
            )?;
            let stats = data.get(i).ok_or_else(|| {
                BAMIndexError::Index(format!("Index {i} out of bounds for length {}", data.len()))
            })?;
            if let Some(stats) = stats {
                write!(
                    output,
                    "\tAligned= {}\tUnaligned= {}",
                    stats.aligned, stats.unaligned
                )?;
            }
            writeln!(output)?;
        }
        writeln!(
            output,
            "NoCoordinateCount= {}",
            data[0].unwrap_or_default().unplaced
        )?;
        Ok(())
    }

    pub fn getAlignedRecordCount(&self) -> i32 {
        self.aligned
    }
    pub fn getUnalignedRecordCount(&self) -> i32 {
        self.unaligned
    }
    pub fn getNoCoordinateRecordCount(&self) -> i64 {
        self.unplaced
    }
    pub fn getFirstOffset(&self) -> i64 {
        self.first
    }
    pub fn getLastOffset(&self) -> i64 {
        self.last
    }
    pub fn newReference(&mut self) {
        *self = Self {
            unplaced: self.unplaced,
            ..Self::new()
        };
    }
    pub fn incrementNoCoordinateRecordCount(&mut self) {
        self.unplaced = self.unplaced.wrapping_add(1);
    }
    pub fn recordMetaData(&mut self, record: &SAMRecord) -> Result<(), SAMException> {
        if record.getAlignmentStart() == SAMRecord::NO_ALIGNMENT_START {
            self.incrementNoCoordinateRecordCount();
            return Ok(());
        }
        let chunk = record
            .getFileSource()
            .and_then(SharedBAMFileSpan::sourceChunk)
            .ok_or_else(|| {
                SAMException::withMessage(format!(
                    "BAM cannot be indexed without setting a fileSource for record {}",
                    record.toString().unwrap_or_default()
                ))
            })?
            .map_err(SAMException::withMessage)?;
        self.record_chunk(record, chunk);
        Ok(())
    }
    pub(super) fn record_chunk(&mut self, record: &SAMRecord, chunk: Chunk) {
        self.record_chunk_flags(record.getReadUnmappedFlag(), chunk)
    }
    pub(super) fn record_chunk_flags(&mut self, unmapped: bool, chunk: Chunk) {
        if unmapped {
            self.unaligned = self.unaligned.wrapping_add(1);
        } else {
            self.aligned = self.aligned.wrapping_add(1);
        }
        if self.first == -1 || Pointer::compare(chunk.getChunkStart(), self.first) <= 0 {
            self.first = chunk.getChunkStart();
        }
        if Pointer::compare(self.last, chunk.getChunkEnd()) <= 0 {
            self.last = chunk.getChunkEnd();
        }
    }
    pub(super) fn relocate(&mut self, locate: impl Fn(i64) -> i64) {
        self.first = locate(self.first);
        self.last = locate(self.last);
    }
    pub fn recordBAIEntry(&mut self, entry: &BAIEntry) {
        self.aligned = self.aligned.wrapping_add(entry.getMappedReadsCount());
        self.unplaced = self
            .unplaced
            .wrapping_add(i64::from(entry.getUnmappedUnplacedReadsCount()));
        self.unaligned = self.unaligned.wrapping_add(entry.getUnmappedReadsCount());
        let start = entry.getSliceByteOffsetFromCompressionHeaderStart();
        if self.first == -1 || Pointer::compare(start, self.first) <= 0 {
            self.first = start;
            self.last = start;
        }
    }
    pub fn shift(&self, offset: i64) -> Result<Self, String> {
        Ok(Self {
            first: if self.first == -1 {
                -1
            } else {
                Pointer::shift(self.first, offset)?
            },
            last: if self.last == 0 {
                0
            } else {
                Pointer::shift(self.last, offset)?
            },
            unplaced: 0,
            ..*self
        })
    }
}
