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

//! Native DEFLATE decoders. A gzip-compatible stream has no zlib wrapper.
#![allow(non_snake_case)]
use super::LibdeflateInflater;
use flate2::Decompress;
#[derive(Clone, Copy, Debug)]
pub struct InflaterFactory {
    create: Option<fn(bool) -> Decompress>,
    pub(in crate::htsjdk::samtools::util) mode: InflaterMode,
}
#[derive(Clone, Copy, Debug)]
pub(in crate::htsjdk::samtools::util) enum InflaterMode {
    Libdeflate,
    Stream,
    Intel,
    Reporting(RejectedBlock),
}
/// Receives a complete BGZF member that the decoder could not decode.
/// The returned text replaces the detail of the DataFormatException.
pub(crate) type RejectedBlock = fn(&[u8]) -> String;
impl Default for InflaterFactory {
    fn default() -> Self {
        Self::new()
    }
}
impl InflaterFactory {
    pub const fn new() -> Self {
        Self {
            create: None,
            mode: if cfg!(feature = "libdeflate") {
                InflaterMode::Libdeflate
            } else {
                InflaterMode::Stream
            },
        }
    }
    pub const fn withFactory(create: fn(bool) -> Decompress) -> Self {
        Self {
            create: Some(create),
            mode: InflaterMode::Stream,
        }
    }
    /// Match Picard's Intel inflater using the existing native and streaming
    /// decoders. A complete member reports its actual length. A partial
    /// member can fill the requested prefix without reaching end-of-stream.
    pub const fn forIntelCompatibility() -> Self {
        Self {
            create: None,
            mode: InflaterMode::Intel,
        }
    }
    /// Report the actual number of decoded bytes, as the Inflater of the
    /// Intel GKL does, instead of the requested length: BlockGunzipper then
    /// rejects an overstated ISIZE, and an understated one yields a prefix.
    pub const fn reportingActualLength(mut self, rejected: RejectedBlock) -> Self {
        self.mode = InflaterMode::Reporting(rejected);
        self
    }
    pub(crate) fn supports_parallel_inflate(&self) -> bool {
        cfg!(feature = "libdeflate") && self.create.is_none()
    }
    pub fn makeInflater(&self, gzipCompatible: bool) -> LibdeflateInflater {
        match self.create {
            None => LibdeflateInflater::new(gzipCompatible),
            Some(f) => LibdeflateInflater::custom(gzipCompatible, f(gzipCompatible)),
        }
    }
}
