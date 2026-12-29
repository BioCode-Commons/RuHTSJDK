//! Indexed lookahead over ordinary and block-compressed ASCII readers. The
//! reported position is the start of the buffered line, including virtual offsets.
#![allow(non_snake_case)]

use super::{AsciiLineReader, LineIterator, LineIteratorImpl};
use crate::htsjdk::samtools::util::LocationAware;
use std::io::{self, Read};

pub struct AsciiLineReaderIterator<R: Read> {
    lines: LineIteratorImpl<AsciiLineReader<R>>,
    position: i64,
}

impl<R: Read> AsciiLineReaderIterator<R> {
    pub fn new(reader: impl Into<AsciiLineReader<R>>) -> io::Result<Self> {
        let reader = reader.into();
        let position = reader.tryPosition()?;
        let mut lines = LineIteratorImpl::new(reader);
        lines.hasNext()?;
        Ok(Self { lines, position })
    }

    pub fn hasNext(&mut self) -> io::Result<bool> {
        self.lines.hasNext()
    }

    pub fn getPosition(&self) -> i64 {
        // At EOF there is no stored tuple. Reading beyond a BGZF terminator
        // or closing the reader may have changed the underlying pointer.
        if matches!(self.lines.peek(), Ok(Some(_))) {
            self.position
        } else {
            self.lines.reader().getPosition()
        }
    }

    pub fn peek(&self) -> io::Result<Option<&str>> {
        // The Java outer iterator dereferences the missing tuple at EOF.
        match self.lines.peek()? {
            Some(line) => Ok(Some(line)),
            None => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "NullPointerException",
            )),
        }
    }

    pub fn nextLine(&mut self) -> io::Result<String> {
        let start = self.lines.reader().tryPosition()?;
        let line = self.lines.nextLine()?;
        self.position = start;
        Ok(line)
    }

    pub fn remove(&mut self) -> io::Result<()> {
        self.lines.remove()
    }

    pub fn close(&mut self) {
        self.lines.close();
    }
}

impl<R: Read> LocationAware for AsciiLineReaderIterator<R> {
    fn getPosition(&self) -> i64 {
        Self::getPosition(self)
    }
    fn tryPosition(&self) -> io::Result<i64> {
        if matches!(self.lines.peek(), Ok(Some(_))) {
            Ok(self.position)
        } else {
            self.lines.reader().tryPosition()
        }
    }
}

impl<R: Read> LineIterator for AsciiLineReaderIterator<R> {
    fn hasNext(&mut self) -> io::Result<bool> {
        Self::hasNext(self)
    }

    fn peek(&self) -> io::Result<Option<&str>> {
        Self::peek(self)
    }

    fn nextLine(&mut self) -> io::Result<String> {
        Self::nextLine(self)
    }
}

impl<R: Read> Iterator for AsciiLineReaderIterator<R> {
    type Item = io::Result<String>;

    fn next(&mut self) -> Option<Self::Item> {
        let start = match self.lines.reader().tryPosition() {
            Ok(start) => start,
            Err(e) => return Some(Err(e)),
        };
        let result = self.lines.next()?;
        if result.is_ok() {
            self.position = start;
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        seekablestream::SeekableMemoryStream,
        util::{BlockCompressedInputStream, GzipCodec, GzipFormat},
    };

    // Only a damaged or a foreign file has such a block.
    #[test]
    fn a_position_behind_64_kib_of_a_block_is_an_error() {
        let line = [vec![b'x'; 9999], vec![b'\n']].concat();
        let file = GzipCodec::new()
            .compressWithFormat(&line.repeat(8), GzipFormat::BGZF)
            .unwrap();
        let stream = SeekableMemoryStream::new(file, "memory");
        let stream = BlockCompressedInputStream::fromSeekable(stream);
        let mut lines = AsciiLineReaderIterator::new(stream).unwrap();
        for _ in 0..6 {
            assert_eq!(lines.nextLine().unwrap().len(), 9999);
        }
        assert_eq!(lines.tryPosition().unwrap(), 60000);
        let error = lines.nextLine().unwrap_err().to_string();
        assert_eq!(error, "blockOffset 70000 too large.");
    }
}
