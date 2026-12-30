//! Merge ordered CRAI partitions, shifting each container offset by the
//! initial header length and the lengths of all preceding CRAM parts.
#![allow(non_snake_case)]

use super::{CRAIEntry, CRAIIndex};
use crate::htsjdk::samtools::{util::CustomGzipOutputStream, IndexMerger};
use std::io::{self, BufWriter, Write};

pub struct CRAIIndexMerger<W: Write> {
    output: CustomGzipOutputStream<BufWriter<W>>,
    offset: i64,
}

impl<W: Write> CRAIIndexMerger<W> {
    pub fn new(output: W, header_length: i64) -> io::Result<Self> {
        Ok(Self {
            output: CustomGzipOutputStream::new(BufWriter::new(output), -1)?,
            offset: header_length,
        })
    }
    pub fn processIndex(&mut self, index: &CRAIIndex, part_length: i64) -> io::Result<()> {
        for row in index.getCRAIEntries() {
            Self::shift(row, self.offset)?.writeToStream(&mut self.output)?;
        }
        self.offset = self.offset.wrapping_add(part_length);
        Ok(())
    }
    fn shift(entry: &CRAIEntry, offset: i64) -> io::Result<CRAIEntry> {
        // Revalidate the sequence ID just like the numeric constructor in
        // Java. The text constructor accepts a multi-reference sentinel.
        CRAIEntry::new(
            entry.getSequenceId(),
            entry.getAlignmentStart(),
            entry.getAlignmentSpan(),
            entry.getContainerStartByteOffset().wrapping_add(offset),
            entry.getSliceByteOffsetFromCompressionHeaderStart(),
            entry.getSliceByteSize(),
        )
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn finish(&mut self, _data_file_length: i64) -> io::Result<()> {
        self.output.flush()?;
        self.output.close()
    }
}

impl<W: Write> IndexMerger<CRAIIndex> for CRAIIndexMerger<W> {
    type Output = W;
    fn new(output: W, header_length: i64) -> io::Result<Self> {
        Self::new(output, header_length)
    }
    fn processIndex(&mut self, index: &CRAIIndex, part_length: i64) -> io::Result<()> {
        self.processIndex(index, part_length)
    }
    fn finish(&mut self, data_file_length: i64) -> io::Result<()> {
        self.finish(data_file_length)
    }
}
