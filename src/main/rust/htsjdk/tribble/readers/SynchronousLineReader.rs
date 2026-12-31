/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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
//! Synchronous text input for the UTF-8 profile. For other Java Reader
//! encodings the caller supplies a transcoded UTF-8 stream.
#![allow(non_snake_case)]

use super::LineReader;
use crate::htsjdk::samtools::util::BufferedLineReader;
use std::fmt;
use std::io::{self, Read};

pub struct SynchronousLineReader<R: Read> {
    reader: BufferedLineReader<R>,
}

impl<R: Read> SynchronousLineReader<R> {
    pub fn new(input: R) -> Self {
        Self {
            reader: BufferedLineReader::withBufferSize(input, 8192)
                .expect("positive default buffer size"),
        }
    }

    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        self.reader.readLine()
    }

    pub fn close(&mut self) {
        self.reader.close();
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<R: Read> LineReader for SynchronousLineReader<R> {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        Self::readLine(self)
    }

    fn read_line_into(&mut self, line: &mut String) -> io::Result<bool> {
        self.reader.read_line_into(line)
    }

    fn close(&mut self) {
        Self::close(self);
    }
}

impl<R: Read> fmt::Display for SynchronousLineReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SynchronousLineReader")
    }
}
