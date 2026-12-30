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

use std::io::{self, Read};

struct Input<R> {
    source: R,
    bytes: Box<[u8]>,
    next: usize,
    valid: usize,
}
impl<R> Input<R> {
    fn remaining(&self) -> &[u8] {
        &self.bytes[self.next..self.valid]
    }
}

pub struct FastLineReader<R: Read> {
    input: Option<Input<R>>,
    at_eof: bool,
}

impl<R: Read> FastLineReader<R> {
    pub fn new(input: R) -> io::Result<Self> {
        let mut reader = Self {
            input: Some(Input {
                source: input,
                bytes: vec![0; 512_000].into_boxed_slice(),
                next: 0,
                valid: 0,
            }),
            at_eof: false,
        };
        reader.ensureBufferNotEmpty()?;
        Ok(reader)
    }

    pub fn eof(&self) -> bool {
        self.at_eof
    }

    fn input(&mut self) -> io::Result<&mut Input<R>> {
        self.input
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }

    fn ensureBufferNotEmpty(&mut self) -> io::Result<bool> {
        let input = self.input()?;
        if input.next < input.valid {
            return Ok(true);
        }
        // Java resets nextByte before reading, then assigns numBytes only
        // on success. If the read fails, a caller that catches the error
        // sees the previous buffer again, starting at its first byte.
        input.next = 0;
        let n = loop {
            match input.source.read(&mut input.bytes) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        if n > input.bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Read beyond buffer",
            ));
        }
        input.valid = n;
        self.at_eof = n == 0;
        Ok(!self.at_eof)
    }

    pub fn atEoln(&mut self) -> io::Result<bool> {
        Ok(self.ensureBufferNotEmpty()? && matches!(self.peekByte()?, b'\r' | b'\n'))
    }

    pub fn skipNewlines(&mut self) -> io::Result<bool> {
        let mut skipped = false;
        while self.atEoln()? {
            self.input()?.next += 1;
            skipped = true;
        }
        Ok(skipped)
    }

    pub fn close(&mut self) {
        self.input = None;
    }

    pub fn getByte(&mut self) -> io::Result<u8> {
        let byte = self.peekByte()?;
        self.input()?.next += 1;
        self.ensureBufferNotEmpty()?;
        Ok(byte)
    }

    pub fn peekByte(&self) -> io::Result<u8> {
        let input = self
            .input
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?;
        input
            .remaining()
            .first()
            .copied()
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "Cannot getByte() if EOF."))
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
        let mut copied = 0;
        self.read_to_eoln(dst.len(), |chunk| {
            dst[copied..copied + chunk.len()].copy_from_slice(chunk);
            copied += chunk.len();
        })
    }

    /// Append into initialized storage without filling the unused capacity.
    /// The caller's logical limit is independent of the vector allocation.
    pub(in crate::htsjdk::samtools) fn append_to_eoln(
        &mut self,
        dst: &mut Vec<u8>,
        limit: usize,
    ) -> io::Result<()> {
        self.read_to_eoln(limit - dst.len(), |chunk| dst.extend_from_slice(chunk))?;
        Ok(())
    }

    #[inline]
    fn read_to_eoln(&mut self, limit: usize, mut copy: impl FnMut(&[u8])) -> io::Result<usize> {
        let mut total = 0;
        // Even a zero-capacity call checks for input before the final
        // lookahead, just like the first iteration of the Java do/while.
        while self.ensureBufferNotEmpty()? {
            let input = self.input()?;
            let src = input.remaining();
            let available = src.len().min(limit - total);
            // Only search the bytes that fit. The separator remains unread,
            // even if it is just past the end of the caller's output window.
            let n = memchr::memchr2(b'\r', b'\n', &src[..available]).unwrap_or(available);
            copy(&src[..n]);
            input.next += n;
            total += n;
            if n < available || total == limit {
                break;
            }
        }
        self.ensureBufferNotEmpty()?;
        Ok(total)
    }
}
