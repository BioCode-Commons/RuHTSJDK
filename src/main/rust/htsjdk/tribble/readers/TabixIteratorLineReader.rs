/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Adapt a Tabix query to Tribble's line reader. The owning TabixReader
//! retains responsibility for closing the underlying compressed stream.
#![allow(non_snake_case)]

use super::LineReader;
use crate::htsjdk::samtools::util::RuntimeIOException;
use std::{fmt, io, iter};

pub struct TabixIteratorLineReader<I> {
    iterator: Option<I>,
}

impl TabixIteratorLineReader<iter::Empty<io::Result<String>>> {
    /// A null Java iterator behaves as an exhausted line reader.
    pub fn empty() -> Self {
        Self::fromNullable(None)
    }
}

impl<I: Iterator<Item = io::Result<String>>> TabixIteratorLineReader<I> {
    pub fn new(iterator: I) -> Self {
        Self::fromNullable(Some(iterator))
    }
    pub fn fromNullable(iterator: Option<I>) -> Self {
        Self { iterator }
    }
    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        self.iterator
            .as_mut()
            .and_then(Iterator::next)
            .transpose()
            .map_err(|err| io::Error::new(err.kind(), RuntimeIOException::withCause(err)))
    }
    pub fn close(&mut self) {}
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<I: Iterator<Item = io::Result<String>>> LineReader for TabixIteratorLineReader<I> {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        Self::readLine(self)
    }

    fn close(&mut self) {
        Self::close(self);
    }
}

impl<I> fmt::Display for TabixIteratorLineReader<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TabixIteratorLineReader")
    }
}
