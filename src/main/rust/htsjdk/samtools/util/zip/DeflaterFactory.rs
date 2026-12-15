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
use flate2::{Compress, Compression};
#[derive(Debug, Clone, Copy, Default)]
pub struct DeflaterFactory;
impl DeflaterFactory {
    pub const fn new() -> Self {
        Self
    }
    pub fn makeDeflater(
        &self,
        compressionLevel: i32,
        gzipCompatible: bool,
    ) -> Result<Compress, &'static str> {
        let level = match compressionLevel {
            -1 => Compression::default(),
            0..=9 => Compression::new(compressionLevel as u32),
            _ => return Err("invalid compression level"),
        };
        Ok(Compress::new(level, !gzipCompatible))
    }
    /// True for builds with the optional native BGZF backend. The streaming API uses flate2.
    pub const fn isLibdeflateAvailable() -> bool {
        cfg!(feature = "bgzf-libdeflate")
    }
}
