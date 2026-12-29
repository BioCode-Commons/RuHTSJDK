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
use super::{DeflaterFactory, LibdeflateInflater};
use flate2::Decompress;
#[derive(Clone, Copy, Debug)]
pub struct InflaterFactory {
    backend: Backend,
    rejected: Option<RejectedBlock>,
}
#[derive(Clone, Copy, Debug)]
enum Backend {
    Libdeflate,
    Intel,
    Custom(fn(bool) -> Decompress),
}
/// Receives a complete BGZF member that the decoder could not decode.
/// The returned text replaces the detail of the DataFormatException.
pub type RejectedBlock = fn(&[u8]) -> String;
impl Default for InflaterFactory {
    fn default() -> Self {
        Self::new()
    }
}
impl InflaterFactory {
    /// HTSJDK's own factory, which uses libdeflate.
    pub const fn new() -> Self {
        Self {
            backend: Backend::Libdeflate,
            rejected: None,
        }
    }
    /// BGZF members give the result of the IntelInflaterFactory of the Intel
    /// GKL. Undamaged members are still decoded with libdeflate. For damaged
    /// ones BlockGunzipper reports the exceptions of the IntelInflater.
    pub const fn intel() -> Self {
        Self {
            backend: Backend::Intel,
            rejected: None,
        }
    }
    /// Another name of [`Self::intel`].
    pub const fn forIntelCompatibility() -> Self {
        Self::intel()
    }
    pub const fn withFactory(create: fn(bool) -> Decompress) -> Self {
        Self {
            backend: Backend::Custom(create),
            rejected: None,
        }
    }
    /// Report the actual number of decoded bytes instead of the requested
    /// length: BlockGunzipper then rejects an overstated ISIZE, and an
    /// understated one yields a prefix. Rejected members go to the callback.
    pub const fn reportingActualLength(mut self, rejected: RejectedBlock) -> Self {
        self.rejected = Some(rejected);
        self
    }
    pub(crate) fn supports_parallel_inflate(&self) -> bool {
        cfg!(feature = "libdeflate") && !matches!(self.backend, Backend::Custom(_))
    }
    pub(crate) fn is_intel(&self) -> bool {
        matches!(self.backend, Backend::Intel) && self.rejected.is_none()
    }
    /// HTSJDK's own decoder, or what stands for it in a build without libdeflate.
    pub(crate) fn is_default(&self) -> bool {
        matches!(self.backend, Backend::Libdeflate) && self.rejected.is_none()
    }
    pub(crate) fn rejectedBlock(&self) -> Option<RejectedBlock> {
        self.rejected
    }
    pub fn makeInflater(&self, gzipCompatible: bool) -> LibdeflateInflater {
        if matches!(self.backend, Backend::Libdeflate) {
            DeflaterFactory::isLibdeflateAvailable();
        }
        match self.backend {
            Backend::Libdeflate | Backend::Intel => LibdeflateInflater::new(gzipCompatible),
            Backend::Custom(f) => LibdeflateInflater::custom(gzipCompatible, f(gzipCompatible)),
        }
    }
}
