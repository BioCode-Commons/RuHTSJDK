/*
 * The MIT License
 *
 * Copyright (c) 2026 Tim Fennell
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

//! Whole-buffer compression. Input and output slices model the active array
//! ranges. The native handle is reused until end or drop.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::SAMRecordBuffer;
use flate2::{Compress, Compression, FlushCompress, Status};
use std::io::{self, Cursor};

/// An opt-in Java input binding. The one-shot codec itself keeps no input
/// handle, so ordinary slice-based callers pay no additional storage cost.
pub struct LibdeflateInput<'a, T> {
    pub(super) codec: &'a mut T,
    source: Option<(SAMRecordBuffer, usize, usize)>,
    on_input: fn(&mut T),
}

impl<'a, T> LibdeflateInput<'a, T> {
    pub(super) fn new(codec: &'a mut T, on_input: fn(&mut T)) -> Self {
        Self {
            codec,
            source: None,
            on_input,
        }
    }

    /// Keep a fixed-length Java array and resolve its latest contents on each call.
    /// Use a cloned handle if the original array may change before compression.
    pub fn setInput(&mut self, input: impl Into<SAMRecordBuffer>, offset: usize, length: usize) {
        self.source = Some((input.into(), offset, length));
        (self.on_input)(self.codec);
    }

    /// Heap-backed ByteBuffer. Positions and the limit are array-relative.
    pub fn setInputBuffer(
        &mut self,
        input: &mut Cursor<SAMRecordBuffer>,
        limit: usize,
    ) -> io::Result<()> {
        let start = buffer_position(input.position(), limit, input.get_ref().as_slice().len())?;
        self.setInput(input.get_ref().clone(), start, limit - start);
        input.set_position(limit as u64);
        Ok(())
    }

    /// Direct or read-only ByteBuffer. Java copies the remaining bytes.
    pub fn setInputCopiedBuffer(
        &mut self,
        input: &mut Cursor<impl AsRef<[u8]>>,
        limit: usize,
    ) -> io::Result<()> {
        let bytes = input.get_ref().as_ref();
        let start = buffer_position(input.position(), limit, bytes.len())?;
        self.setInput(bytes[start..limit].to_vec(), 0, limit - start);
        input.set_position(limit as u64);
        Ok(())
    }

    pub(super) fn clear(&mut self) {
        self.source = None;
    }

    pub(super) fn parts(&mut self) -> io::Result<(&mut T, &[u8])> {
        let data = match &self.source {
            None | Some((_, _, 0)) => &[][..],
            Some((bytes, offset, length)) => bytes
                .as_slice()
                .get(*offset..)
                .and_then(|suffix| suffix.get(..*length))
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "Invalid input range")
                })?,
        };
        Ok((self.codec, data))
    }
}

fn buffer_position(position: u64, limit: usize, capacity: usize) -> io::Result<usize> {
    if position > limit as u64 || limit > capacity {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid buffer position or limit",
        ))
    } else {
        Ok(position as usize)
    }
}

impl LibdeflateInput<'_, LibdeflateDeflater> {
    pub fn reset(&mut self) {
        self.clear();
        self.codec.reset();
    }

    pub fn finish(&mut self) {
        self.codec.finish();
    }

    pub fn finished(&self) -> bool {
        self.codec.finished()
    }

    pub fn deflate(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let (codec, input) = self.parts()?;
        codec.deflate(input, output)
    }
}

pub struct LibdeflateDeflater {
    #[cfg(feature = "libdeflate")]
    native: Option<libdeflater::Compressor>,
    stream: Option<Compress>,
    nowrap: bool,
    level: Compression,
    closed: bool,
    finishing: bool,
    done: bool,
    counts: (u64, u64),
}

impl LibdeflateDeflater {
    /// Borrow the codec for repeated Java-style input and output calls.
    pub fn javaInput(&mut self) -> LibdeflateInput<'_, Self> {
        LibdeflateInput::new(self, |codec| codec.done = false)
    }

    pub fn new(level: i32, nowrap: bool) -> Result<Self, &'static str> {
        let compression = match level {
            -1 => Compression::default(),
            0..=9 => Compression::new(level as u32),
            _ => return Err("invalid compression level"),
        };
        #[cfg(feature = "libdeflate")]
        let native = libdeflater::Compressor::new(
            libdeflater::CompressionLvl::new(compression.level() as i32)
                .map_err(|_| "invalid compression level")?,
        );
        Ok(Self {
            #[cfg(feature = "libdeflate")]
            native: Some(native),
            stream: None,
            nowrap,
            level: compression,
            closed: false,
            finishing: false,
            done: false,
            counts: (0, 0),
        })
    }
    pub fn reset(&mut self) {
        self.finishing = false;
        self.done = false;
        self.counts = (0, 0);
        if let Some(s) = self.stream.as_mut() {
            s.reset();
        }
    }
    pub fn finish(&mut self) {
        self.finishing = true;
    }
    pub fn finished(&self) -> bool {
        self.finishing && self.done
    }
    pub fn total_in(&self) -> u64 {
        self.counts.0
    }
    pub fn total_out(&self) -> u64 {
        self.counts.1
    }

    /// A short destination returns zero and leaves finished() false.
    pub fn deflate(&mut self, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        if self.closed {
            return Err(io::Error::other("Deflater has been closed"));
        }
        self.done = false;
        if input.is_empty() {
            self.done = true;
            self.counts = (0, 0);
            return Ok(0);
        }
        #[cfg(feature = "libdeflate")]
        if let Some(c) = self.native.as_mut() {
            let n = if self.nowrap {
                c.deflate_compress(input, output)
            } else {
                c.zlib_compress(input, output)
            };
            match n {
                Ok(n) => {
                    self.done = true;
                    self.counts = (input.len() as u64, n as u64);
                    return Ok(n);
                }
                Err(libdeflater::CompressionError::InsufficientSpace) => {
                    self.counts = (0, 0);
                    return Ok(0);
                }
            }
        }
        let s = self
            .stream
            .get_or_insert_with(|| Compress::new(self.level, !self.nowrap));
        s.reset();
        self.done = s
            .compress(input, output, FlushCompress::Finish)
            .map_err(io::Error::other)?
            == Status::StreamEnd;
        self.counts = (s.total_in(), s.total_out());
        Ok(if self.done { s.total_out() as usize } else { 0 })
    }

    /// A complete input can use the one-shot backend. An incremental input
    /// must keep the streaming compressor's history until the next reset.
    pub fn compress(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        flush: FlushCompress,
    ) -> io::Result<Status> {
        if self.closed {
            return Err(io::Error::other("Deflater has been closed"));
        }
        if flush == FlushCompress::Finish && self.counts == (0, 0) {
            self.finish();
            self.deflate(input, output)?;
            return Ok(if self.done {
                Status::StreamEnd
            } else {
                Status::BufError
            });
        }
        let s = self
            .stream
            .get_or_insert_with(|| Compress::new(self.level, !self.nowrap));
        let result = s.compress(input, output, flush).map_err(io::Error::other)?;
        self.finishing = flush == FlushCompress::Finish;
        self.done = result == Status::StreamEnd;
        self.counts = (s.total_in(), s.total_out());
        Ok(result)
    }
    pub fn end(&mut self) {
        #[cfg(feature = "libdeflate")]
        {
            self.native = None;
        }
        self.stream = None;
        self.closed = true;
    }
}
