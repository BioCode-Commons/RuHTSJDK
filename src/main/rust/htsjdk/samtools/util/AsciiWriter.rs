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
//! Buffered conversion of Java UTF-16 character units to their low bytes.
//! Call close or flush explicitly to receive I/O errors.
#![allow(non_snake_case)]

use std::io::{self, Write};

const BUFFER_SIZE: usize = 128 * 1024;

pub struct AsciiWriter<W: Write> {
    output: Option<W>,
    buffer: Vec<u8>,
    // Bytes already accepted by the underlying writer during this drain.
    written: usize,
    drain_on_drop: bool,
}

impl<W: Write> AsciiWriter<W> {
    pub fn new(output: W) -> Self {
        Self {
            output: Some(output),
            buffer: Vec::with_capacity(BUFFER_SIZE),
            written: 0,
            drain_on_drop: true,
        }
    }

    /// Preserve the last flush boundary if a file writer is abandoned.
    pub(in crate::htsjdk::samtools) fn discard_pending_on_drop(&mut self) {
        self.drain_on_drop = false;
    }

    fn drain(&mut self) -> io::Result<()> {
        let output = self.output.as_mut().ok_or_else(closed)?;
        while self.written < self.buffer.len() {
            match output.write(&self.buffer[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.written += n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        self.buffer.clear();
        self.written = 0;
        Ok(())
    }

    /// After a short write followed by an error, retrying flush resumes at
    /// the first unwritten buffered byte. A failed automatic drain can leave
    /// later characters of the original input unconsumed.
    pub fn flush(&mut self) -> io::Result<()> {
        self.drain()?;
        self.output.as_mut().ok_or_else(closed)?.flush()
    }

    pub fn close(&mut self) -> io::Result<()> {
        if self.output.is_some() {
            self.flush()?;
            self.output = None;
        }
        Ok(())
    }

    /// Java write(char[], offset, length). Offsets count UTF-16 units.
    pub fn write(&mut self, chars: &[u16], offset: usize, length: usize) -> io::Result<()> {
        if length == 0 {
            return Ok(());
        }
        let units = chars
            .get(offset..)
            .and_then(|s| s.get(..length))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "Invalid character range")
            })?;
        self.append_bytes(units.iter().map(|&ch| ch as u8))
    }

    /// Java Writer.write(String), including both code units for supplementary characters.
    pub fn writeString(&mut self, text: &str) -> io::Result<()> {
        if text.is_ascii() {
            return self.write_field::<0>(text.as_bytes());
        }
        self.append_bytes(text.encode_utf16().map(|ch| ch as u8))
    }

    /// Java Writer.write(int).
    pub fn writeChar(&mut self, ch: i32) -> io::Result<()> {
        self.append_bytes(std::iter::once(ch as u8))
    }

    /// The decimal fields in SAM are ASCII. Keep the same buffer boundaries
    /// as writeString without constructing a String for each integer.
    pub(in crate::htsjdk::samtools) fn write_decimal(&mut self, value: i64) -> io::Result<()> {
        let mut buf = [0u8; 20];
        let mut n = value.unsigned_abs();
        let mut pos = buf.len();
        loop {
            pos -= 1;
            buf[pos] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        if value < 0 {
            pos -= 1;
            buf[pos] = b'-';
        }
        self.write_field::<0>(&buf[pos..])
    }

    /// All parts have been converted to ASCII and the caller has finished
    /// validating the record. Preserve every drain and short-write boundary.
    pub(in crate::htsjdk::samtools) fn write_ascii_row<const N: usize>(
        &mut self,
        parts: [&[u8]; N],
    ) -> io::Result<()> {
        if self.output.is_some()
            && parts.iter().map(|p| p.len()).sum::<usize>() < BUFFER_SIZE - self.buffer.len()
        {
            for part in parts {
                self.buffer.extend_from_slice(part);
            }
            return Ok(());
        }
        for part in parts {
            self.write_field::<0>(part)?;
        }
        Ok(())
    }

    /// Copy a field into the current buffer, draining at the same boundaries
    /// as writeString. The caller validates Phred scores before adding 33.
    pub(in crate::htsjdk::samtools) fn write_field<const OFFSET: u8>(
        &mut self,
        mut field: &[u8],
    ) -> io::Result<()> {
        if self.output.is_none() {
            return Err(closed());
        }
        while !field.is_empty() {
            if self.buffer.len() == BUFFER_SIZE {
                self.drain()?;
            }
            let n = field.len().min(BUFFER_SIZE - self.buffer.len());
            let (part, rest) = field.split_at(n);
            if OFFSET == 0 {
                self.buffer.extend_from_slice(part);
            } else {
                self.buffer.extend(part.iter().map(|&b| b + OFFSET));
            }
            if self.buffer.len() == BUFFER_SIZE {
                self.drain()?;
            }
            field = rest;
        }
        Ok(())
    }

    fn append_bytes(&mut self, bytes: impl Iterator<Item = u8>) -> io::Result<()> {
        if self.output.is_none() {
            return Err(closed());
        }
        for byte in bytes {
            if self.buffer.len() == BUFFER_SIZE {
                self.drain()?;
            }
            self.buffer.push(byte);
            if self.buffer.len() == BUFFER_SIZE {
                self.drain()?;
            }
        }
        Ok(())
    }
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")
}

impl<W: Write> Drop for AsciiWriter<W> {
    fn drop(&mut self) {
        if self.drain_on_drop && self.output.is_some() && !self.buffer.is_empty() {
            let _ = self.drain();
        }
    }
}
