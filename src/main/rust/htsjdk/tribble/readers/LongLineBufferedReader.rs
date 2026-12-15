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

//! Buffered UTF-8 input. Offsets, marks, and read counts use Java UTF-16
//! units. The line accumulator is reused across calls, including long records.
#![allow(non_snake_case)]

use super::LineReader;
use crate::htsjdk::samtools::util::decode_utf8;
use std::io::{self, Read};

const CHUNK: usize = 8192;
const LF: u16 = b'\n' as u16;
const CR: u16 = b'\r' as u16;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// The character source sits below the marked buffer. Decoding may split
/// a surrogate pair across reads, even when the caller requests one unit.
struct Utf8Source<R> {
    input: R,
    bytes: Vec<u8>,
    pending: usize,
    decoded: Vec<u16>,
    next: usize,
    ready: Option<fn(&mut R) -> io::Result<bool>>,
}

impl<R: Read> Utf8Source<R> {
    fn refill(&mut self) -> io::Result<bool> {
        loop {
            let n = match self.input.read(&mut self.bytes[self.pending..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            let end = self.pending + n;
            if end == 0 {
                return Ok(false);
            }
            // Keep a partial trailing UTF-8 sequence for the next read.
            // At EOF the decoder emits a replacement for the incomplete unit.
            let mut split = end;
            if n > 0 {
                for i in (end.saturating_sub(3)..end).rev() {
                    let width = match self.bytes[i] {
                        0x80..=0xbf => continue,
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => 1,
                    };
                    if i + width > end {
                        split = i;
                    }
                    break;
                }
            }
            self.pending = end - split;
            self.decoded.clear();
            self.next = 0;
            let chunk = &self.bytes[..split];
            if chunk.is_ascii() {
                self.decoded.extend(chunk.iter().map(|&b| u16::from(b)));
            } else if let Ok(text) = std::str::from_utf8(chunk) {
                self.decoded.extend(text.encode_utf16());
            } else {
                self.decoded
                    .extend(decode_utf8(chunk.to_vec()).encode_utf16());
            }
            self.bytes.copy_within(split..end, 0);
            if !self.decoded.is_empty() {
                return Ok(true);
            }
        }
    }

    fn ready(&mut self) -> io::Result<bool> {
        if self.next < self.decoded.len() {
            return Ok(true);
        }
        if let Some(ready) = self.ready {
            return ready(&mut self.input);
        }
        match self.refill() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            result => result,
        }
    }

    fn read(&mut self, units: &mut [u16]) -> io::Result<usize> {
        let mut written = 0;
        while written < units.len() {
            if self.next == self.decoded.len() {
                if written != 0 && !self.ready()? {
                    break;
                }
                if self.next == self.decoded.len() && !self.refill()? {
                    break;
                }
            }
            let count = (units.len() - written).min(self.decoded.len() - self.next);
            units[written..written + count]
                .copy_from_slice(&self.decoded[self.next..self.next + count]);
            self.next += count;
            written += count;
        }
        Ok(written)
    }
}

#[derive(Clone, Copy)]
enum Mark {
    Unmarked,
    Invalidated,
    Valid {
        index: usize,
        limit: usize,
        skip_lf: bool,
    },
}

pub struct LongLineBufferedReader<R: Read> {
    source: Option<Utf8Source<R>>,
    buffer: Vec<u16>,
    next: usize,
    end: usize,
    mark: Mark,
    skip_lf: bool,
    line: Vec<u16>,
}

impl<R: Read> LongLineBufferedReader<R> {
    /// For finite UTF-8 streams such as local files and in-memory cursors.
    pub fn new(input: R) -> Self {
        Self::withBufferSize(input, CHUNK as i32).expect("positive default size")
    }

    pub fn withBufferSize(input: R, size: i32) -> io::Result<Self> {
        Self::withReadiness(input, size, None)
    }

    /// Supply the equivalent of Reader.ready for a stream that can block.
    /// With no callback, readiness uses a bounded read into the decoder.
    pub fn withReadiness(
        input: R,
        size: i32,
        ready: Option<fn(&mut R) -> io::Result<bool>>,
    ) -> io::Result<Self> {
        if size <= 0 {
            return Err(invalid("Buffer size <= 0"));
        }
        Ok(Self {
            source: Some(Utf8Source {
                input,
                bytes: vec![0; CHUNK],
                pending: 0,
                decoded: Vec::with_capacity(CHUNK),
                next: 0,
                ready,
            }),
            buffer: vec![0; size as usize],
            next: 0,
            end: 0,
            mark: Mark::Unmarked,
            skip_lf: false,
            line: Vec::with_capacity(80),
        })
    }

    fn ensure_open(&self) -> io::Result<()> {
        if self.source.is_none() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"));
        }
        Ok(())
    }

    fn fill(&mut self) -> io::Result<bool> {
        let mut dst = 0;
        if let Mark::Valid {
            index,
            limit,
            skip_lf,
        } = self.mark
        {
            let delta = self.next - index;
            if delta >= limit {
                self.mark = Mark::Invalidated;
            } else {
                if limit > self.buffer.len() {
                    self.buffer.resize(limit, 0);
                }
                self.buffer.copy_within(index..self.next, 0);
                self.mark = Mark::Valid {
                    index: 0,
                    limit,
                    skip_lf,
                };
                dst = delta;
                self.next = delta;
                self.end = delta;
            }
        }
        let n = self
            .source
            .as_mut()
            .unwrap()
            .read(&mut self.buffer[dst..])?;
        if n > 0 {
            self.end = dst + n;
            self.next = dst;
        }
        Ok(n > 0)
    }

    fn prepare(&mut self) -> io::Result<bool> {
        if self.next == self.end && !self.fill()? {
            return Ok(false);
        }
        if self.skip_lf {
            self.skip_lf = false;
            if self.buffer[self.next] == LF {
                self.next += 1;
                if self.next == self.end {
                    return self.fill();
                }
            }
        }
        Ok(true)
    }

    /// Return one unsigned UTF-16 unit, or -1 at EOF.
    pub fn read(&mut self) -> io::Result<i32> {
        self.ensure_open()?;
        if !self.prepare()? {
            return Ok(-1);
        }
        let value = self.buffer[self.next];
        self.next += 1;
        Ok(i32::from(value))
    }

    fn read_once(&mut self, out: &mut [u16]) -> io::Result<usize> {
        if self.next == self.end
            && out.len() >= self.buffer.len()
            && !matches!(self.mark, Mark::Valid { .. })
            && !self.skip_lf
        {
            return self.source.as_mut().unwrap().read(out);
        }
        if !self.prepare()? {
            return Ok(0);
        }
        let n = out.len().min(self.end - self.next);
        out[..n].copy_from_slice(&self.buffer[self.next..self.next + n]);
        self.next += n;
        Ok(n)
    }

    pub fn readBuffer(&mut self, out: &mut [u16]) -> io::Result<i32> {
        let len = i32::try_from(out.len()).map_err(|_| invalid("IndexOutOfBoundsException"))?;
        self.readRange(out, 0, len)
    }

    /// The char array overload returns zero for a zero-length request at EOF.
    pub fn readRange(&mut self, out: &mut [u16], offset: i32, len: i32) -> io::Result<i32> {
        self.ensure_open()?;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| invalid("IndexOutOfBoundsException"))?;
        let target = out
            .get_mut(offset as usize..end as usize)
            .ok_or_else(|| invalid("IndexOutOfBoundsException"))?;
        if target.is_empty() {
            return Ok(0);
        }
        let mut n = self.read_once(target)?;
        if n == 0 {
            return Ok(-1);
        }
        while n < target.len() && self.source.as_mut().unwrap().ready()? {
            let extra = self.read_once(&mut target[n..])?;
            if extra == 0 {
                break;
            }
            n += extra;
        }
        Ok(n as i32)
    }

    /// Read a complete line without its terminator. The borrowed units also
    /// preserve a lone surrogate after a preceding single-unit read.
    pub fn readLineUnits(&mut self) -> io::Result<Option<&[u16]>> {
        self.ensure_open()?;
        self.line.clear();
        if !self.prepare()? {
            return Ok(None);
        }
        loop {
            let tail = &self.buffer[self.next..self.end];
            if let Some(length) = tail.iter().position(|&ch| ch == LF || ch == CR) {
                self.line.extend_from_slice(&tail[..length]);
                self.skip_lf = tail[length] == CR;
                self.next += length + 1;
                break;
            }
            self.line.extend_from_slice(tail);
            self.next = self.end;
            if !self.fill()? {
                break;
            }
        }
        Ok(Some(&self.line))
    }

    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        Ok(self.readLineUnits()?.map(String::from_utf16_lossy))
    }

    pub fn skip(&mut self, n: i64) -> io::Result<i64> {
        if n < 0 {
            return Err(invalid("skip value is negative"));
        }
        self.ensure_open()?;
        let mut remaining = n;
        while remaining > 0 && self.prepare()? {
            let amount = remaining.min((self.end - self.next) as i64);
            self.next += amount as usize;
            remaining -= amount;
        }
        Ok(n - remaining)
    }

    pub fn ready(&mut self) -> io::Result<bool> {
        self.ensure_open()?;
        if self.skip_lf {
            if self.next == self.end && self.source.as_mut().unwrap().ready()? {
                self.fill()?;
            }
            if self.next < self.end {
                if self.buffer[self.next] == LF {
                    self.next += 1;
                }
                self.skip_lf = false;
            }
        }
        Ok(self.next < self.end || self.source.as_mut().unwrap().ready()?)
    }

    pub const fn markSupported(&self) -> bool {
        true
    }

    pub fn mark(&mut self, read_ahead_limit: i32) -> io::Result<()> {
        if read_ahead_limit < 0 {
            return Err(invalid("Read-ahead limit < 0"));
        }
        self.ensure_open()?;
        self.mark = Mark::Valid {
            index: self.next,
            limit: read_ahead_limit as usize,
            skip_lf: self.skip_lf,
        };
        Ok(())
    }

    pub fn reset(&mut self) -> io::Result<()> {
        self.ensure_open()?;
        match self.mark {
            Mark::Unmarked => Err(io::Error::other("Stream not marked")),
            Mark::Invalidated => Err(io::Error::other("Mark invalid")),
            Mark::Valid { index, skip_lf, .. } => {
                self.next = index;
                self.skip_lf = skip_lf;
                Ok(())
            }
        }
    }

    pub fn close(&mut self) {
        self.source = None;
        self.buffer = Vec::new();
    }
}

impl<R: Read> LineReader for LongLineBufferedReader<R> {
    fn readLine(&mut self) -> io::Result<Option<String>> {
        Self::readLine(self)
    }

    fn close(&mut self) {
        Self::close(self);
    }
}
