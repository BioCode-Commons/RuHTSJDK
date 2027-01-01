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

//! One complete raw DEFLATE or zlib member per call. A custom factory can
//! override the default implementation with a streaming decoder.
#![allow(non_snake_case)]
use super::LibdeflateInput;
use flate2::{Decompress, FlushDecompress, Status};
use std::io;
pub struct LibdeflateInflater {
    #[cfg(feature = "libdeflate")]
    native: Option<libdeflater::Decompressor>,
    stream: Option<Decompress>,
    nowrap: bool,
    closed: bool,
}
impl LibdeflateInput<'_, LibdeflateInflater> {
    pub fn reset(&mut self) {
        self.clear();
        self.codec.reset(!self.codec.nowrap);
    }

    pub fn inflate(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let (codec, input) = self.parts()?;
        codec.inflate(input, output)
    }
}

impl LibdeflateInflater {
    /// Borrow the codec for repeated Java-style input and output calls.
    pub fn javaInput(&mut self) -> LibdeflateInput<'_, Self> {
        LibdeflateInput::new(self, |_| {})
    }

    pub fn new(nowrap: bool) -> Self {
        Self {
            #[cfg(feature = "libdeflate")]
            native: Some(libdeflater::Decompressor::new()),
            stream: None,
            nowrap,
            closed: false,
        }
    }
    pub(super) fn custom(nowrap: bool, stream: Decompress) -> Self {
        Self {
            #[cfg(feature = "libdeflate")]
            native: None,
            stream: Some(stream),
            nowrap,
            closed: false,
        }
    }
    pub fn reset(&mut self, zlib_header: bool) {
        self.nowrap = !zlib_header;
        if let Some(s) = self.stream.as_mut() {
            s.reset(zlib_header);
        }
    }
    pub(crate) fn total_in(&self) -> u64 {
        self.stream.as_ref().map_or(0, Decompress::total_in)
    }
    pub(crate) fn total_out(&self) -> u64 {
        self.stream.as_ref().map_or(0, Decompress::total_out)
    }
    /// Streaming extension for unknown output lengths and caller overrides.
    pub fn decompress(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        flush: FlushDecompress,
    ) -> io::Result<Status> {
        if self.closed {
            return Err(io::Error::other("Inflater has been closed"));
        }
        self.stream
            .get_or_insert_with(|| Decompress::new(!self.nowrap))
            .decompress(input, output, flush)
            .map_err(io::Error::other)
    }
    #[cfg(feature = "libdeflate")]
    pub(crate) fn nativeBlock(
        &mut self,
        input: &[u8],
        output: &mut [u8],
    ) -> Option<Result<usize, libdeflater::DecompressionError>> {
        let d = self.native.as_mut()?;
        Some(if self.nowrap {
            d.deflate_decompress(input, output)
        } else {
            d.zlib_decompress(input, output)
        })
    }
    /// HTSJDK's native inflater reports the requested output length on success.
    pub fn inflate(&mut self, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        if self.closed {
            return Err(io::Error::other("Inflater has been closed"));
        }
        if input.is_empty() || output.is_empty() {
            return Ok(0);
        }
        #[cfg(feature = "libdeflate")]
        if let Some(value) = self.nativeBlock(input, output) {
            value.map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(output.len());
        }
        self.reset(!self.nowrap);
        let status = self.decompress(input, output, FlushDecompress::Finish)?;
        if status != Status::StreamEnd {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Error inflating DEFLATE data",
            ));
        }
        Ok(self.total_out() as usize)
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
