//! Synchronous record sink corresponding to htsjdk.samtools.fastq.FastqWriter.

use super::FastqRecord;
use std::io;

pub trait FastqWriter {
    fn write(&mut self, rec: &FastqRecord) -> io::Result<()>;
    fn close(&mut self) -> io::Result<()>;
}
