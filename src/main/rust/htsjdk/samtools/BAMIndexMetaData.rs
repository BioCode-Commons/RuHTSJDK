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
    cram::BAIEntry, util::BlockCompressedFilePointerUtil as Pointer, Chunk, SAMException,
    SAMRecord, SharedBAMFileSpan,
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
        if record.getReadUnmappedFlag() {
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
        Ok(())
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
