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
        let position = reader.getPosition();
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
        let start = self.lines.reader().getPosition();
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
        let start = self.lines.reader().getPosition();
        let result = self.lines.next()?;
        if result.is_ok() {
            self.position = start;
        }
        Some(result)
    }
}
