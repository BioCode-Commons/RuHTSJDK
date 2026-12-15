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
use flate2::{Compress, Compression, FlushCompress, Status};
use std::io;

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
