/*
 * Copyright (c) 2007-2009 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */
//! Positional text input with ordinary byte offsets or BGZF virtual pointers.
//! Ordinary streams map each byte to U+0000..U+00FF. BGZF streams use the
//! block decoder's UTF-8 readLine implementation.
#![allow(non_snake_case)]

use super::{BlockCompressedAsciiLineReader, LineReader, PositionalBufferedStream};
use crate::htsjdk::samtools::util::{BlockCompressedInputStream, LocationAware};
use std::fmt;
use std::io::{self, Read};

enum Source<R: Read> {
    Positional(PositionalBufferedStream<R>),
    Compressed(BlockCompressedAsciiLineReader<R>),
}

pub struct AsciiLineReader<R: Read> {
    stream: Source<R>,
    terminator_length: i32,
}

impl<R: Read> From<PositionalBufferedStream<R>> for AsciiLineReader<R> {
    fn from(stream: PositionalBufferedStream<R>) -> Self {
        Self {
            stream: Source::Positional(stream),
            terminator_length: -1,
        }
    }
}

impl<R: Read> From<BlockCompressedAsciiLineReader<R>> for AsciiLineReader<R> {
    fn from(stream: BlockCompressedAsciiLineReader<R>) -> Self {
        Self {
            stream: Source::Compressed(stream),
            terminator_length: -1,
        }
    }
}

impl<'a> From<BlockCompressedInputStream<'a>> for AsciiLineReader<BlockCompressedInputStream<'a>> {
    fn from(stream: BlockCompressedInputStream<'a>) -> Self {
        BlockCompressedAsciiLineReader::new(stream).into()
    }
}

impl<R: Read> AsciiLineReader<R> {
    /// Wrap an ordinary input once. Like the Java InputStream constructor,
    /// this counts uncompressed bytes even if the input is a BGZF decoder.
    pub fn new(input: R) -> Self {
        Self::from(PositionalBufferedStream::new(input))
    }

    /// Preserve the current position of a PositionalBufferedStream or the
    /// virtual pointer of a BlockCompressedInputStream without rebuffering.
    pub fn from(stream: impl Into<Self>) -> Self {
        stream.into()
    }

    pub fn getPosition(&self) -> i64 {
        match &self.stream {
            Source::Positional(s) => s.getPosition(),
            Source::Compressed(s) => s.getPosition(),
        }
    }

    /// -1 initially, 0 for an unterminated line, 1 for CR/LF, 2 for CRLF.
    /// An EOF read without a line leaves the previous value unchanged.
    /// The compressed reader always returns -1.
    pub fn getLineTerminatorLength(&self) -> i32 {
        self.terminator_length
    }

    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        match &mut self.stream {
            Source::Positional(s) => read_line(s, &mut self.terminator_length),
            Source::Compressed(s) => s.readLine(),
        }
    }

    /// Java's deprecated readLine(PositionalBufferedStream) overload.
    pub fn readLineFrom<T: Read>(
        &mut self,
        stream: &mut PositionalBufferedStream<T>,
    ) -> io::Result<Option<String>> {
        match &mut self.stream {
            Source::Positional(_) => read_line(stream, &mut self.terminator_length),
            Source::Compressed(s) => s.readLineFrom(stream),
        }
    }

    pub fn close(&mut self) {
        match &mut self.stream {
            Source::Positional(s) => s.close(),
            Source::Compressed(s) => s.close(),
        }
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

fn read_line<R: Read>(
    stream: &mut PositionalBufferedStream<R>,
    length: &mut i32,
) -> io::Result<Option<String>> {
    let mut line = String::new();
    loop {
        match stream.read()? {
            -1 if line.is_empty() => return Ok(None),
            -1 => {
                *length = 0;
                break;
            }
            13 if stream.peek()? == 10 => {
                stream.read()?;
                *length = 2;
                break;
            }
            10 | 13 => {
                *length = 1;
                break;
            }
            byte => line.push(char::from(byte as u8)),
        }
    }
    Ok(Some(line))
}

impl<R: Read> LineReader for AsciiLineReader<R> {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        Self::readLine(self)
    }

    fn close(&mut self) {
        Self::close(self);
    }
}

impl<R: Read> LocationAware for AsciiLineReader<R> {
    fn getPosition(&self) -> i64 {
        Self::getPosition(self)
    }
}

impl<R: Read> fmt::Display for AsciiLineReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.stream {
            Source::Positional(s) => write!(f, "AsciiLineReader({})", s.getPosition()),
            Source::Compressed(s) => fmt::Display::fmt(s, f),
        }
    }
}
