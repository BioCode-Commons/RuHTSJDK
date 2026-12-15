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
use flate2::Decompress;
#[derive(Clone, Copy, Debug)]
pub struct InflaterFactory {
    create: fn(bool) -> Decompress,
    #[cfg(feature = "bgzf-libdeflate")]
    pub(crate) whole_block: bool,
}
impl Default for InflaterFactory {
    fn default() -> Self {
        Self::new()
    }
}
impl InflaterFactory {
    pub const fn new() -> Self {
        Self {
            create: |raw| Decompress::new(!raw),
            #[cfg(feature = "bgzf-libdeflate")]
            whole_block: true,
        }
    }
    pub const fn withFactory(create: fn(bool) -> Decompress) -> Self {
        Self {
            create,
            #[cfg(feature = "bgzf-libdeflate")]
            whole_block: false,
        }
    }
    pub fn makeInflater(&self, gzipCompatible: bool) -> Decompress {
        (self.create)(gzipCompatible)
    }
}
