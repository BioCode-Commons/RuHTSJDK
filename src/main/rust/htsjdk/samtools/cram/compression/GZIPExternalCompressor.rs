/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Single-member gzip compression for CRAM blocks. Native GzipCodec
//! validates Java strategy hints but selects its own DEFLATE strategy.
//! Compressed bytes can differ between DEFLATE implementations.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::ExternalCompressor;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::util::{BlockCompressedStreamConstants, GzipCodec};
use std::{
    borrow::Cow,
    cell::RefCell,
    fmt,
    io::{self, ErrorKind},
};

pub struct GZIPExternalCompressor {
    level: i32,
    codec: RefCell<GzipCodec>,
}
impl Default for GZIPExternalCompressor {
    fn default() -> Self {
        Self {
            level: BlockCompressedStreamConstants::DEFAULT_COMPRESSION_LEVEL,
            codec: RefCell::new(GzipCodec::new()),
        }
    }
}
impl GZIPExternalCompressor {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn withCompressionLevel(level: i32) -> io::Result<Self> {
        Self::withStrategy(level, 0)
    }
    pub fn withStrategy(level: i32, strategy: i32) -> io::Result<Self> {
        if !(0..=9).contains(&level) {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("Invalid compression level ({level}) requested for CRAM GZIP compression"),
            ));
        }
        let codec = GzipCodec::withStrategy(level, strategy)
            .map_err(|msg| io::Error::new(ErrorKind::InvalidInput, msg))?;
        Ok(Self {
            level,
            codec: RefCell::new(codec),
        })
    }
    pub const fn getWriteCompressionLevel(&self) -> i32 {
        self.level
    }
}
impl ExternalCompressor for GZIPExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        _context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        self.codec.borrow_mut().compress(data).map(Cow::Owned)
    }
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        self.codec.borrow_mut().decompress(data).map(Cow::Owned)
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::GZIP)
    }
    fn codec(&self) -> Option<(Method, i32)> {
        Some((Method::GZIP, self.level))
    }
    fn comparison_arg(&self) -> Option<i32> {
        Some(self.level)
    }
    fn hashCode(&self) -> i32 {
        Method::GZIP
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(self.level)
    }
}
impl fmt::Display for GZIPExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}({})", Method::GZIP, self.level)
    }
}
