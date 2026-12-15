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
//! Lazily buffered input. Positions count consumed bytes in the supplied
//! stream, including when the caller has already decompressed the input.
//! These offsets cannot substitute for virtual pointers in a BGZF index.
#![allow(non_snake_case)]

use super::Positional;
use crate::htsjdk::samtools::util::LocationAware;
use std::io::{self, Read};

pub struct PositionalBufferedStream<R: Read> {
    input: Option<R>,
    buffer: Vec<u8>,
    next: usize,
    end: usize,
    eof: bool,
    position: i64,
}

impl<R: Read> PositionalBufferedStream<R> {
    pub fn new(input: R) -> Self {
        Self::buffered(input, 512_000)
    }

    /// A positive size is required to make progress on a nonempty stream.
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
            buffer: vec![0; size],
            next: 0,
            end: 0,
            eof: false,
            position: 0,
        }
    }

    fn refill(&mut self) -> io::Result<()> {
        if self.next == self.end && !self.eof {
            let input = self
                .input
                .as_mut()
                .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?;
            loop {
                match input.read(&mut self.buffer) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => {
                        self.end = result?;
                        self.next = 0;
                        self.eof = self.end == 0;
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// Consume one byte-oriented line in buffered spans. Each byte maps to
    /// the Java character of the same value, even in a valid UTF-8 sequence.
    pub(super) fn read_ascii_line(&mut self, length: &mut i32) -> io::Result<Option<String>> {
        let mut line = String::new();
        loop {
            self.refill()?;
            if self.eof {
                if line.is_empty() {
                    return Ok(None);
                }
                *length = 0;
                return Ok(Some(line));
            }
            let available = &self.buffer[self.next..self.end];
            let n = available
                .iter()
                .position(|&b| matches!(b, 10 | 13))
                .unwrap_or(available.len());
            let data = &available[..n];
            // Extend the common ASCII path in one operation. On non-ASCII
            // input, decoding UTF-8 would combine successive input bytes.
            if data.is_ascii() {
                line.push_str(std::str::from_utf8(data).expect("ASCII is valid UTF-8"));
            } else {
                line.extend(data.iter().copied().map(char::from));
            }
            let terminator = available.get(n).copied();
            let consumed = n + usize::from(terminator.is_some());
            self.next += consumed;
            self.position = self.position.wrapping_add(consumed as i64);
            if let Some(last) = terminator {
                if last == 13 && self.peek()? == 10 {
                    self.read()?;
                    *length = 2;
                } else {
                    *length = 1;
                }
                return Ok(Some(line));
            }
        }
    }

    pub fn getPosition(&self) -> i64 {
        self.position
    }

    pub fn isDone(&mut self) -> io::Result<bool> {
        self.refill()?;
        Ok(self.eof)
    }

    pub fn peek(&mut self) -> io::Result<i32> {
        if self.isDone()? {
            Ok(-1)
        } else {
            Ok(i32::from(self.buffer[self.next]))
        }
    }

    /// Java read() returns an unsigned byte or -1.
    pub fn read(&mut self) -> io::Result<i32> {
        let byte = self.peek()?;
        if byte >= 0 {
            self.next += 1;
            self.position = self.position.wrapping_add(1);
        }
        Ok(byte)
    }

    pub fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<i32> {
        let len = bytes.len();
        self.readRange(bytes, 0, len)
    }

    /// Java read(byte[], start, len) fills the request unless EOF intervenes.
    pub fn readRange(&mut self, bytes: &mut [u8], start: usize, len: usize) -> io::Result<i32> {
        if len == 0 {
            return Ok(0);
        }
        if self.eof {
            return Ok(-1);
        }
        let dst = bytes
            .get_mut(start..)
            .and_then(|s| s.get_mut(..len))
            .filter(|s| s.len() <= i32::MAX as usize)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid byte range"))?;
        let mut total = 0;
        while total < len && !self.isDone()? {
            let n = (self.end - self.next).min(len - total);
            dst[total..total + n].copy_from_slice(&self.buffer[self.next..self.next + n]);
            total += n;
            self.next += n;
        }
        self.position = self.position.wrapping_add(total as i64);
        Ok(if total == 0 { -1 } else { total as i32 })
    }

    pub fn skip(&mut self, n_bytes: i64) -> io::Result<i64> {
        let mut skipped = 0;
        while skipped < n_bytes && !self.isDone()? {
            let n = (n_bytes - skipped).min((self.end - self.next) as i64);
            self.next += n as usize;
            skipped += n;
        }
        self.position = self.position.wrapping_add(skipped);
        Ok(skipped)
    }

    pub fn close(&mut self) {
        self.input = None;
    }
}

impl<R: Read> LocationAware for PositionalBufferedStream<R> {
    fn getPosition(&self) -> i64 {
        self.position
    }
}

impl<R: Read> Positional for PositionalBufferedStream<R> {
    fn isDone(&mut self) -> io::Result<bool> {
        Self::isDone(self)
    }

    fn skip(&mut self, n_bytes: i64) -> io::Result<i64> {
        Self::skip(self, n_bytes)
    }

    fn peek(&mut self) -> io::Result<i32> {
        Self::peek(self)
    }
}

impl<R: Read> Read for PositionalBufferedStream<R> {
    /// The Rust adapter uses zero at EOF and returns the available buffered prefix.
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if dst.is_empty() || self.isDone()? {
            return Ok(0);
        }
        let n = dst.len().min(self.end - self.next);
        dst[..n].copy_from_slice(&self.buffer[self.next..self.next + n]);
        self.next += n;
        self.position = self.position.wrapping_add(n as i64);
        Ok(n)
    }
}
