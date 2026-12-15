/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Container metadata only. A CRAM 3.x header carries a little-endian CRC.
//! HTSJDK reads that field without validating it and recomputes it on write.
#![allow(non_snake_case)]
use super::super::{
    common::CRAMVersion,
    io::{CRC32OutputStream, CramInput, CramInt, CramIntArray, ITF8, LTF8},
    r#ref::ReferenceContext,
};
use super::AlignmentContext;
use std::{
    fmt,
    io::{self, Write},
};

#[derive(Clone, Debug)]
pub struct ContainerHeader {
    alignment: AlignmentContext,
    blocks: i32,
    size: i32,
    records: i32,
    global_counter: i64,
    bases: i64,
    landmarks: Vec<i32>,
    checksum: i32,
}
impl ContainerHeader {
    // Encoded EOF block lengths, including the four-byte CRC starting in CRAM 3.
    pub(crate) const EOF_BLOCK_SIZE_V2: i32 = 11;
    pub(crate) const EOF_BLOCK_SIZE_V3: i32 = 15;
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        alignment: AlignmentContext,
        blocks: i32,
        size: i32,
        records: i32,
        global_counter: i64,
        bases: i64,
        landmarks: Vec<i32>,
        checksum: i32,
    ) -> Self {
        Self {
            alignment,
            blocks,
            size,
            records,
            global_counter,
            bases,
            landmarks,
            checksum,
        }
    }

    pub fn partial(
        alignment: AlignmentContext,
        blocks: i32,
        records: i32,
        global_counter: i64,
        bases: i32,
    ) -> Self {
        Self::new(
            alignment,
            blocks,
            0,
            records,
            global_counter,
            i64::from(bases),
            Vec::new(),
            0,
        )
    }

    pub fn fromInputStream(
        version: &CRAMVersion,
        input: &mut (impl CramInput + ?Sized),
    ) -> io::Result<Self> {
        let size = CramInt::readInt32(input)?;
        let reference = ReferenceContext::new(ITF8::readUnsignedITF8(input)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let start = ITF8::readUnsignedITF8(input)?;
        let span = ITF8::readUnsignedITF8(input)?;
        let alignment = AlignmentContext::new(reference, start, span);
        let records = ITF8::readUnsignedITF8(input)?;
        let global_counter = LTF8::readUnsignedLTF8(input)?;
        let bases = LTF8::readUnsignedLTF8(input)?;
        let blocks = ITF8::readUnsignedITF8(input)?;
        let landmarks = CramIntArray::arrayAsList(input)?;
        let checksum = if version.getMajor() >= 3 {
            CramInt::readInt32(input)?
        } else {
            0
        };
        Ok(Self::new(
            alignment,
            blocks,
            size,
            records,
            global_counter,
            bases,
            landmarks,
            checksum,
        ))
    }

    pub fn makeSAMFileHeaderContainer(size: i32) -> Self {
        Self::new(
            AlignmentContext::UNMAPPED_UNPLACED_CONTEXT,
            1,
            size,
            0,
            0,
            0,
            Vec::new(),
            0,
        )
    }
    pub const fn getContainerBlocksByteSize(&self) -> i32 {
        self.size
    }
    pub fn setContainerBlocksByteSize(&mut self, size: i32) {
        self.size = size;
    }
    pub const fn getAlignmentContext(&self) -> &AlignmentContext {
        &self.alignment
    }
    pub const fn getNumberOfRecords(&self) -> i32 {
        self.records
    }
    pub const fn getGlobalRecordCounter(&self) -> i64 {
        self.global_counter
    }
    pub const fn getBaseCount(&self) -> i64 {
        self.bases
    }
    pub const fn getBlockCount(&self) -> i32 {
        self.blocks
    }
    pub fn getLandmarks(&self) -> &[i32] {
        &self.landmarks
    }
    pub fn getLandmarksMut(&mut self) -> &mut Vec<i32> {
        &mut self.landmarks
    }
    pub fn setLandmarks(&mut self, landmarks: Vec<i32>) {
        self.landmarks = landmarks;
    }
    pub const fn getChecksum(&self) -> i32 {
        self.checksum
    }

    pub fn write(&self, version: &CRAMVersion, out: &mut (impl Write + ?Sized)) -> io::Result<i32> {
        let mut crc = CRC32OutputStream::new(&mut *out);
        let mut length = CramInt::writeInt32(self.size, &mut crc)? / 8;
        for field in [
            self.alignment.getReferenceContext().getReferenceContextID(),
            self.alignment.getAlignmentStart(),
            self.alignment.getAlignmentSpan(),
            self.records,
        ] {
            length += ITF8::writeUnsignedITF8(field, &mut crc)? / 8;
        }
        length += LTF8::writeUnsignedLTF8(self.global_counter, &mut crc)? / 8;
        length += LTF8::writeUnsignedLTF8(self.bases, &mut crc)? / 8;
        length += ITF8::writeUnsignedITF8(self.blocks, &mut crc)? / 8;
        // The list's bit count uses a Java int accumulator and may wrap.
        let bits = CramIntArray::write(&self.landmarks, &mut crc)?;
        length += bits.wrapping_add(7) / 8;
        if version.getMajor() >= 3 {
            let checksum = crc.getCrc32_LittleEndian();
            out.write_all(&checksum)?;
            length += 4;
        }
        Ok(length)
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
    pub fn isEOF(&self) -> bool {
        matches!(self.size, Self::EOF_BLOCK_SIZE_V2 | Self::EOF_BLOCK_SIZE_V3)
            && self.alignment.getReferenceContext().isUnmappedUnplaced()
            && self.alignment.getAlignmentStart() == AlignmentContext::EOF_ALIGNMENT_START
            && self.blocks == 1
            && self.records == 0
    }
}
impl fmt::Display for ContainerHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, nRecords={}, nBlocks={}, nBases={}, globalCounter={}",
            self.alignment, self.records, self.blocks, self.bases, self.global_counter
        )
    }
}
