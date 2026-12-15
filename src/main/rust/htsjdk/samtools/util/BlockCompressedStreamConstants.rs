/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! Header layout, size bounds and the canonical BGZF end marker from HTSJDK.
pub struct BlockCompressedStreamConstants;
impl BlockCompressedStreamConstants {
    pub const BLOCK_HEADER_LENGTH: usize = 18;
    pub const BLOCK_LENGTH_OFFSET: usize = 16;
    pub const BLOCK_FOOTER_LENGTH: usize = 8;
    pub const MAX_COMPRESSED_BLOCK_SIZE: usize = 64 * 1024;
    pub const GZIP_OVERHEAD: usize = Self::BLOCK_HEADER_LENGTH + Self::BLOCK_FOOTER_LENGTH + 2;
    pub const NO_COMPRESSION_OVERHEAD: usize = 10;
    pub const DEFAULT_UNCOMPRESSED_BLOCK_SIZE: usize =
        Self::MAX_COMPRESSED_BLOCK_SIZE - (Self::GZIP_OVERHEAD + Self::NO_COMPRESSION_OVERHEAD);
    pub const GZIP_ID1: u8 = 31;
    pub const GZIP_ID2: u8 = 139;
    pub const GZIP_FLG: u8 = 4;
    pub const GZIP_XFL: u8 = 0;
    pub const GZIP_XLEN: u16 = 6;
    pub const GZIP_CM_DEFLATE: u8 = 8;
    /// Default without a Java compression_level property override.
    pub const DEFAULT_COMPRESSION_LEVEL: i32 = 5;
    pub const GZIP_OS_UNKNOWN: u8 = 255;
    pub const BGZF_ID1: u8 = 66;
    pub const BGZF_ID2: u8 = 67;
    pub const BGZF_LEN: u8 = 2;
    pub const GZIP_BLOCK_PREAMBLE: [u8; 16] = [
        Self::GZIP_ID1,
        Self::GZIP_ID2,
        Self::GZIP_CM_DEFLATE,
        Self::GZIP_FLG,
        0,
        0,
        0,
        0,
        Self::GZIP_XFL,
        Self::GZIP_OS_UNKNOWN,
        Self::GZIP_XLEN as u8,
        0,
        Self::BGZF_ID1,
        Self::BGZF_ID2,
        Self::BGZF_LEN,
        0,
    ];
    pub const EMPTY_GZIP_BLOCK: [u8; 28] = {
        let mut block = [0; 28];
        let mut i = 0;
        while i < Self::GZIP_BLOCK_PREAMBLE.len() {
            block[i] = Self::GZIP_BLOCK_PREAMBLE[i];
            i += 1;
        }
        block[Self::BLOCK_LENGTH_OFFSET] = block.len() as u8 - 1;
        block[Self::BLOCK_HEADER_LENGTH] = 3;
        block
    };
}
