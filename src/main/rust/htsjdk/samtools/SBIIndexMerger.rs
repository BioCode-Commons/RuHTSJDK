/*
 * The MIT License
 *
 * Copyright (c) 2018 The Broad Institute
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

//! Merge SBI indexes for consecutive parts of one BGZF file.
#![allow(non_snake_case)]

use super::{
    util::BlockCompressedFilePointerUtil as Pointer, IndexMerger, SBIIndex, SBIIndexHeader,
    SBIIndexWriter,
};
use std::io::{self, Write};

pub struct SBIIndexMerger<W: Write> {
    writer: SBIIndexWriter<W>,
    granularity: i64,
    offset: i64,
    records: i64,
    final_offset: i64,
}

impl<W: Write> SBIIndexMerger<W> {
    pub fn new(output: W, header_length: i64) -> io::Result<Self> {
        Ok(Self {
            writer: SBIIndexWriter::new(output)?,
            granularity: -1,
            offset: header_length,
            records: 0,
            final_offset: 0,
        })
    }

    pub fn processIndex(&mut self, index: &SBIIndex, part_length: i64) -> io::Result<()> {
        self.processIndexWithLog(index, part_length, io::stderr())
    }

    /// The SBI merger advances by the file length recorded in the part's
    /// header. The common interface's separate part length is ignored.
    /// A custom log destination can capture the mixed-granularity warning.
    pub(crate) fn processIndexWithLog(
        &mut self,
        index: &SBIIndex,
        _part_length: i64,
        mut warnings: impl Write,
    ) -> io::Result<()> {
        let offsets = index.getVirtualOffsets();
        let shift = self.offset;
        let shifted = |v| {
            Pointer::shift(v, shift).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
        };
        for &v in &offsets[..offsets.len() - 1] {
            self.writer.writeVirtualOffset(shifted(v)?)?;
        }
        self.final_offset = shifted(offsets[offsets.len() - 1])?;
        let header = index.getHeader();
        self.offset = self.offset.wrapping_add(header.getFileLength());
        self.records = self.records.wrapping_add(header.getTotalNumberOfRecords());
        if self.granularity == -1 {
            self.granularity = header.getGranularity();
        } else if self.granularity > 0 && self.granularity != header.getGranularity() {
            let _ = writeln!(
                warnings,
                "WARNING\tSBIIndexMerger\tDifferent granularities so setting to 0 (unspecified)"
            );
            self.granularity = 0;
        }
        Ok(())
    }

    pub fn finish(&mut self, data_file_length: i64) -> io::Result<()> {
        let header = SBIIndexHeader::new(
            data_file_length,
            SBIIndexWriter::<W>::EMPTY_MD5.to_vec(),
            SBIIndexWriter::<W>::EMPTY_UUID.to_vec(),
            self.records,
            self.granularity,
        );
        self.writer.finishWithHeader(&header, self.final_offset)
    }
}

impl<W: Write> IndexMerger<SBIIndex> for SBIIndexMerger<W> {
    type Output = W;
    fn new(output: W, header_length: i64) -> io::Result<Self> {
        Self::new(output, header_length)
    }

    fn processIndex(&mut self, index: &SBIIndex, part_length: i64) -> io::Result<()> {
        self.processIndex(index, part_length)
    }

    fn finish(&mut self, data_file_length: i64) -> io::Result<()> {
        self.finish(data_file_length)
    }
}
