//! Lazy one-line lookahead with Java AbstractIterator ordering.
//! peek() before the first hasNext() or next() returns None.
#![allow(non_snake_case)]

use super::{LineIterator, LineReader};
use std::fmt;
use std::io;

pub struct LineIteratorImpl<L: LineReader> {
    reader: L,
    started: bool,
    next_line: Option<String>,
    failed: bool,
}

impl<L: LineReader> LineIteratorImpl<L> {
    pub fn new(reader: L) -> Self {
        Self {
            reader,
            started: false,
            next_line: None,
            failed: false,
        }
    }

    pub(super) fn reader(&self) -> &L {
        &self.reader
    }

    pub fn hasNext(&mut self) -> io::Result<bool> {
        if !self.started {
            self.next_line = self.reader.readLine()?;
            self.started = true;
        }
        Ok(self.next_line.is_some())
    }

    pub fn peek(&self) -> io::Result<Option<&str>> {
        Ok(self.next_line.as_deref())
    }

    /// Read ahead before yielding the current line, including for the last line.
    pub fn nextLine(&mut self) -> io::Result<String> {
        if !self.hasNext()? {
            return Err(exhausted());
        }
        let following = self.reader.readLine()?;
        std::mem::replace(&mut self.next_line, following).ok_or_else(exhausted)
    }

    /// Append the next bytes, beginning with the line that `nextLine` returns.
    pub(in crate::htsjdk) fn readMore(&mut self, bytes: &mut Vec<u8>) -> io::Result<bool> {
        if let Some(line) = self.next_line.take() {
            bytes.extend_from_slice(line.as_bytes());
            bytes.push(b'\n');
            return Ok(true);
        }
        self.reader.readMore(bytes)
    }

    pub fn remove(&mut self) -> io::Result<()> {
        LineIterator::remove(self)
    }

    pub fn close(&mut self) {
        self.reader.close();
    }

    pub fn toString(&self) -> String
    where
        L: fmt::Display,
    {
        self.to_string()
    }
}

fn exhausted() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "NoSuchElementException")
}

impl<L: LineReader> LineIterator for LineIteratorImpl<L> {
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

impl<L: LineReader> Iterator for LineIteratorImpl<L> {
    type Item = io::Result<String>;

    /// The Rust iterator yields an I/O error once. The explicit Java-style
    /// methods remain available for callers that want to retry.
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let result = match self.hasNext() {
            Ok(false) => return None,
            Ok(true) => self.nextLine(),
            Err(error) => Err(error),
        };
        self.failed = result.is_err();
        Some(result)
    }
}

impl<L: LineReader + fmt::Display> fmt::Display for LineIteratorImpl<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LineIteratorImpl({})", self.reader)
    }
}
