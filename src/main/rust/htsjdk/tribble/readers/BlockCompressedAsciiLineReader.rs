//! BGZF line reader with no buffering above the block decoder. A line's
//! position remains a virtual file pointer suitable for an index.
#![allow(non_snake_case)]

use super::{LineReader, PositionalBufferedStream};
use crate::htsjdk::samtools::util::{BlockCompressedInputStream, LocationAware};
use std::fmt;
use std::io::{self, Read};

/// Only a BlockCompressedInputStream can construct this reader. Keeping the
/// concrete stream type allows AsciiLineReader to own borrowed inputs without
/// imposing a static lifetime on its existing generic API.
pub struct BlockCompressedAsciiLineReader<R: Read = BlockCompressedInputStream<'static>> {
    stream: R,
    read_line: fn(&mut R) -> io::Result<Option<String>>,
    position: fn(&R) -> i64,
    try_position: fn(&R) -> io::Result<i64>,
    close: fn(&mut R) -> io::Result<()>,
}

impl<'a> BlockCompressedAsciiLineReader<BlockCompressedInputStream<'a>> {
    pub fn new(stream: BlockCompressedInputStream<'a>) -> Self {
        Self {
            stream,
            read_line: BlockCompressedInputStream::readLine,
            position: BlockCompressedInputStream::getPosition,
            try_position: BlockCompressedInputStream::filePointer,
            close: BlockCompressedInputStream::close,
        }
    }
}

impl<R: Read> BlockCompressedAsciiLineReader<R> {
    pub fn getPosition(&self) -> i64 {
        (self.position)(&self.stream)
    }

    /// The Java subclass delegates directly to the BGZF decoder. Its
    /// inherited terminator-length field is never updated.
    pub const fn getLineTerminatorLength(&self) -> i32 {
        -1
    }

    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        (self.read_line)(&mut self.stream)
    }

    pub fn readLineFrom<T: Read>(
        &mut self,
        _stream: &mut PositionalBufferedStream<T>,
    ) -> io::Result<Option<String>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "A BlockCompressedAsciiLineReader class cannot be used to read from a PositionalBufferedStream",
        ))
    }

    /// CloserUtil suppresses checked I/O errors during close.
    pub fn close(&mut self) {
        let _ = (self.close)(&mut self.stream);
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<R: Read> LocationAware for BlockCompressedAsciiLineReader<R> {
    fn getPosition(&self) -> i64 {
        Self::getPosition(self)
    }
    fn tryPosition(&self) -> io::Result<i64> {
        (self.try_position)(&self.stream)
    }
}

impl<R: Read> LineReader for BlockCompressedAsciiLineReader<R> {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        Self::readLine(self)
    }

    fn close(&mut self) {
        Self::close(self)
    }
}

impl<R: Read> fmt::Display for BlockCompressedAsciiLineReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The superclass stores no PositionalBufferedStream for BGZF.
        f.write_str("AsciiLineReader(closed)")
    }
}
