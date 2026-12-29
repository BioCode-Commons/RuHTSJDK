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

//! Native DEFLATE encoders with Java compression-level semantics.
#![allow(non_snake_case)]
use super::LibdeflateDeflater;
use crate::htsjdk::samtools::util::Log;
use std::sync::Once;

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub struct DeflaterFactory {
    intel: bool,
}
impl DeflaterFactory {
    /// HTSJDK's own factory, which uses libdeflate.
    pub const fn new() -> Self {
        Self { intel: false }
    }
    /// The place of the IntelDeflaterFactory of the Intel GKL. It uses the same encoder, but
    /// does not ask for libdeflate, so nothing is logged about it.
    pub const fn intel() -> Self {
        Self { intel: true }
    }
    /// Use raw DEFLATE for a gzip member and zlib framing otherwise.
    pub fn makeDeflater(
        &self,
        compressionLevel: i32,
        gzipCompatible: bool,
    ) -> Result<LibdeflateDeflater, &'static str> {
        if !self.intel {
            Self::isLibdeflateAvailable();
        }
        // Only the fallback and Intel factories accept the JDK default.
        let level = if compressionLevel == -1 && (self.intel || !cfg!(feature = "libdeflate")) {
            flate2::Compression::default().level() as i32
        } else {
            compressionLevel
        };
        LibdeflateDeflater::new(level, gzipCompatible)
    }
    /// As in HTSJDK, the first call logs the answer.
    pub fn isLibdeflateAvailable() -> bool {
        static LOGGED: Once = Once::new();
        let available = cfg!(feature = "libdeflate");
        LOGGED.call_once(|| {
            Log::getInstance("DeflaterFactory").info([if available {
                "libdeflate is available; using libdeflate for DEFLATE compression."
            } else {
                "libdeflate is not available; falling back to JDK deflater."
            }]);
        });
        available
    }
}
