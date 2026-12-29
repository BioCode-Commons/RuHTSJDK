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
//! Byte-oriented input with a 512000-byte buffer and eager lookahead.
//! Byte values retain the Java byte's bit pattern as u8.
#![allow(non_snake_case)]

use std::io::{self, BufRead, BufReader, Read};

pub struct FastLineReader<R: Read> {
    input: Option<BufReader<R>>,
    at_eof: bool,
}

impl<R: Read> FastLineReader<R> {
    /// Each request has this size.
    pub(crate) const BUFFER: usize = 512_000;

    pub fn new(input: R) -> io::Result<Self> {
        let mut reader = Self {
            input: Some(BufReader::with_capacity(Self::BUFFER, input)),
            at_eof: false,
        };
        reader.ensureBufferNotEmpty()?;
        Ok(reader)
    }

    pub fn eof(&self) -> bool {
        self.at_eof
    }

    fn input(&mut self) -> io::Result<&mut BufReader<R>> {
        self.input
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }

    fn ensureBufferNotEmpty(&mut self) -> io::Result<bool> {
        loop {
            match self.input()?.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => {
                    self.at_eof = result?.is_empty();
                    return Ok(!self.at_eof);
                }
            }
        }
    }

    pub fn atEoln(&mut self) -> io::Result<bool> {
        Ok(self.ensureBufferNotEmpty()? && matches!(self.peekByte()?, b'\r' | b'\n'))
    }

    pub fn skipNewlines(&mut self) -> io::Result<bool> {
        let mut skipped = false;
        while self.ensureBufferNotEmpty()? {
            let input = self.input()?;
            let available = input.buffer();
            let n = available
                .iter()
                .take_while(|&&b| matches!(b, b'\r' | b'\n'))
                .count();
            let more = n == available.len();
            input.consume(n);
            skipped |= n != 0;
            if !more {
                break;
            }
        }
        Ok(skipped)
    }

    pub fn close(&mut self) {
        self.input = None;
    }

    pub fn getByte(&mut self) -> io::Result<u8> {
        let byte = self.peekByte()?;
        self.input()?.consume(1);
        self.ensureBufferNotEmpty()?;
        Ok(byte)
    }

    pub fn peekByte(&self) -> io::Result<u8> {
        let input = self
            .input
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?;
        input
            .buffer()
            .first()
            .copied()
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "Cannot getByte() if EOF."))
    }

    // Equivalence: EQH-FASTA-SEQUENTIAL
    /// `readToEndOfOutputBufferOrEoln` for a buffer that holds `limit` bytes and is filled
    /// up to the end of `output`.
    pub(crate) fn appendToEoln(&mut self, output: &mut Vec<u8>, limit: usize) -> io::Result<()> {
        while output.len() < limit && self.ensureBufferNotEmpty()? {
            let input = self.input()?;
            let src = input.buffer();
            let src = &src[..src.len().min(limit - output.len())];
            let end = memchr::memchr2(b'\r', b'\n', src);
            let n = end.unwrap_or(src.len());
            output.extend_from_slice(&src[..n]);
            input.consume(n);
            if end.is_some() {
                break;
            }
        }
        self.ensureBufferNotEmpty()?;
        Ok(())
    }

    /// Copy at most the available space, leaving the terminator for skipNewlines.
    pub fn readToEndOfOutputBufferOrEoln(
        &mut self,
        output: &mut [u8],
        start_output_index: usize,
    ) -> io::Result<usize> {
        let dst = output.get_mut(start_output_index..).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Invalid output buffer index")
        })?;
        let mut total = 0;
        while total < dst.len() && self.ensureBufferNotEmpty()? {
            let input = self.input()?;
            let src = input.buffer();
            let available = src.len().min(dst.len() - total);
            // Only search the bytes that fit. The separator remains unread,
            // even if it is just past the end of the caller's output window.
            let n = memchr::memchr2(b'\r', b'\n', &src[..available]).unwrap_or(available);
            dst[total..total + n].copy_from_slice(&src[..n]);
            input.consume(n);
            total += n;
            if n < available {
                break;
            }
        }
        self.ensureBufferNotEmpty()?;
        Ok(total)
    }
}
