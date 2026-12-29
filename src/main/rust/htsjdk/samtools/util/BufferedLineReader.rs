/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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
//! UTF-8 line input with Java LineNumberReader lookahead and line counting.
//! The buffer size controls byte reads. A decoded character can span several reads.
#![allow(non_snake_case)]

use super::{LineReader, RuntimeIOException};
use std::borrow::Cow;
use std::io::{self, Cursor, Read};

pub struct BufferedLineReader<R: Read> {
    input: Option<R>,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    skip_lf: bool,
    line_number: i32,
    /// What becomes of an `IOException` of the input.
    thrown: fn(io::Error) -> io::Error,
}

impl<'a> BufferedLineReader<Cursor<Cow<'a, [u8]>>> {
    pub fn fromString(s: &'a str) -> Self {
        // HTSJDK's fallback for strings near the Java array limit is an
        // InputStream returning one byte per UTF-16 unit.
        let bytes = if s.len() >= (i32::MAX as usize / 3)
            && (s.encode_utf16().count() as f32) * 3.0 >= i32::MAX as f32
        {
            Cow::Owned(s.encode_utf16().map(|ch| ch as u8).collect())
        } else {
            Cow::Borrowed(s.as_bytes())
        };
        Self::new(Cursor::new(bytes))
    }
}

impl<R: Read> BufferedLineReader<R> {
    pub const EOF_VALUE: i32 = <Self as LineReader>::EOF_VALUE;

    pub fn new(input: R) -> Self {
        Self::buffered(input, 128 * 1024)
    }

    /// `java.io.BufferedReader`, which does not wrap an `IOException`.
    pub(crate) fn ofJava(input: R) -> Self {
        Self {
            thrown: |e| e,
            ..Self::new(input)
        }
    }

    pub fn withBufferSize(input: R, size: i32) -> io::Result<Self> {
        if size <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Buffer size <= 0",
            ));
        }
        Ok(Self::buffered(input, size as usize))
    }

    fn buffered(input: R, size: usize) -> Self {
        Self {
            input: Some(input),
            // Preserve up to three bytes of a UTF-8 prefix during lookahead.
            buffer: vec![0; size + 3],
            start: 0,
            end: 0,
            skip_lf: false,
            line_number: 0,
            thrown: RuntimeIOException::rethrow,
        }
    }

    // Called with a minimum in 1..=4. A short read can split a UTF-8 character.
    fn ensure(&mut self, minimum: usize) -> io::Result<bool> {
        let input = self
            .input
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?;
        while self.end - self.start < minimum {
            if self.start != 0 {
                self.buffer.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            let limit = self.end + (self.buffer.len() - 3);
            match input.read(&mut self.buffer[self.end..limit]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(0) => return Ok(false),
                result => self.end += result.map_err(self.thrown)?,
            }
        }
        Ok(true)
    }

    // Defer the optional LF so that a lone CR can finish a line immediately.
    fn prepare(&mut self) -> io::Result<bool> {
        if !self.ensure(1)? {
            return Ok(false);
        }
        if self.skip_lf {
            self.skip_lf = false;
            if self.buffer[self.start] == b'\n' {
                self.start += 1;
                return self.ensure(1);
            }
        }
        Ok(true)
    }

    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        if !self.prepare()? {
            return Ok(None);
        }
        let mut line = Vec::new();
        loop {
            let bytes = &self.buffer[self.start..self.end];
            if let Some(n) = memchr::memchr2(b'\r', b'\n', bytes) {
                if line.is_empty() {
                    let text = match std::str::from_utf8(&bytes[..n]) {
                        Ok(text) => text.to_owned(),
                        Err(_) => decode_utf8(bytes[..n].to_vec()),
                    };
                    self.skip_lf = bytes[n] == b'\r';
                    self.start += n + 1;
                    self.line_number = self.line_number.wrapping_add(1);
                    return Ok(Some(text));
                }
                line.extend_from_slice(&bytes[..n]);
                self.skip_lf = bytes[n] == b'\r';
                self.start += n + 1;
                break;
            }
            line.extend_from_slice(bytes);
            self.start = self.end;
            if !self.ensure(1)? {
                break;
            }
        }
        self.line_number = self.line_number.wrapping_add(1);
        Ok(Some(decode_utf8(line)))
    }

    /// Append the bytes that `readLine` would look at next, with the same request to the
    /// input. False stands for its end.
    pub(in crate::htsjdk) fn read_more(&mut self, bytes: &mut Vec<u8>) -> io::Result<bool> {
        let start = bytes.len();
        if self.start < self.end {
            bytes.extend_from_slice(&self.buffer[self.start..self.end]);
            self.start = self.end;
        } else {
            let input = self
                .input
                .as_mut()
                .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?;
            bytes.resize(start + self.buffer.len() - 3, 0);
            let read = loop {
                match input.read(&mut bytes[start..]) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    read => break read,
                }
            };
            bytes.truncate(start + *read.as_ref().unwrap_or(&0));
            if read.map_err(RuntimeIOException::rethrow)? == 0 {
                return Ok(false);
            }
        }
        if std::mem::take(&mut self.skip_lf) && bytes[start] == b'\n' {
            bytes.remove(start);
        }
        Ok(true)
    }

    pub fn peek(&mut self) -> io::Result<i32> {
        if !self.prepare()? {
            return Ok(Self::EOF_VALUE);
        }
        let width = match self.buffer[self.start] {
            b'\r' => return Ok(i32::from(b'\n')),
            b @ 0..=127 => return Ok(i32::from(b)),
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Ok(0xfffd),
        };
        for n in 2..=width {
            if !self.ensure(n)? || self.buffer[self.start + n - 1] & 0xc0 != 0x80 {
                return Ok(0xfffd);
            }
        }
        let bytes = &self.buffer[self.start..self.start + width];
        Ok(std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.encode_utf16().next())
            .map_or(0xfffd, i32::from))
    }

    pub fn getLineNumber(&self) -> i32 {
        self.line_number
    }

    pub fn setLineNumber(&mut self, number: i32) {
        self.line_number = number;
    }

    pub fn close(&mut self) {
        self.input = None;
    }
}

// Java's documentation promises a replacement for malformed input, but not how many. By observation
// an encoded surrogate becomes one U+FFFD (rule I5 in docs/stream_buffering.md of java-behavior),
// for which `from_utf8_lossy` gives two or three. Elsewhere the two agree. The result was the same
// as that of `new String(bytes, UTF_8)` and `InputStreamReader` in Java 17 for all sequences of 1
// to 4 bytes from 25 values at the limits of the ranges in Unicode table 3-7.
pub(crate) fn decode_utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|error| {
        let mut bytes = error.as_bytes();
        let mut decoded = String::with_capacity(bytes.len());
        while let Some(i) = bytes
            .windows(2)
            .position(|b| b[0] == 0xed && b[1] & 0xe0 == 0xa0)
        {
            decoded.push_str(&String::from_utf8_lossy(&bytes[..i]));
            decoded.push('\u{fffd}');
            bytes = &bytes[i + 2..];
            if bytes.first().is_some_and(|b| b & 0xc0 == 0x80) {
                bytes = &bytes[1..];
            }
        }
        decoded.push_str(&String::from_utf8_lossy(bytes));
        decoded
    })
}

impl<R: Read> LineReader for BufferedLineReader<R> {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        Self::readLine(self)
    }

    fn getLineNumber(&self) -> i32 {
        Self::getLineNumber(self)
    }

    fn peek(&mut self) -> io::Result<i32> {
        Self::peek(self)
    }

    fn close(&mut self) {
        Self::close(self);
    }
}
