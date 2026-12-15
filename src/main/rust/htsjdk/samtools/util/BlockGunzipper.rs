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

//! Reusable decoder for a single HTSJDK-style BGZF block.
//! Input and output may start at arbitrary offsets in larger buffers.
#![allow(non_snake_case)]
use super::super::SAMFormatException;
use super::{zip::InflaterFactory, BlockCompressedStreamConstants as C};
use flate2::{Decompress, FlushDecompress};
use std::{
    io::{self, ErrorKind},
    sync::RwLock,
};

static FACTORY: RwLock<InflaterFactory> = RwLock::new(InflaterFactory::new());
pub struct BlockGunzipper {
    inflater: Decompress,
    #[cfg(feature = "bgzf-libdeflate")]
    native: Option<libdeflater::Decompressor>,
    scratch: Vec<u8>,
    check_crcs: bool,
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        SAMFormatException::withMessage(message),
    )
}
fn bounds() -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, "IndexOutOfBoundsException")
}
impl Default for BlockGunzipper {
    fn default() -> Self {
        Self::new()
    }
}
impl BlockGunzipper {
    pub fn new() -> Self {
        Self::withInflaterFactory(Self::getDefaultInflaterFactory())
    }
    pub fn withInflaterFactory(factory: InflaterFactory) -> Self {
        Self {
            inflater: factory.makeInflater(true),
            #[cfg(feature = "bgzf-libdeflate")]
            native: factory.whole_block.then(libdeflater::Decompressor::new),
            scratch: Vec::new(),
            check_crcs: false,
        }
    }
    pub fn setDefaultInflaterFactory(
        factory: impl Into<Option<InflaterFactory>>,
    ) -> Result<(), &'static str> {
        let factory = factory.into().ok_or("null inflaterFactory")?;
        *FACTORY.write().unwrap_or_else(|e| e.into_inner()) = factory;
        Ok(())
    }
    pub fn getDefaultInflaterFactory() -> InflaterFactory {
        *FACTORY.read().unwrap_or_else(|e| e.into_inner())
    }
    pub fn setCheckCrcs(&mut self, check: bool) {
        self.check_crcs = check;
    }
    pub fn unzipBlock(&mut self, dest: &mut [u8], src: &[u8], length: usize) -> io::Result<usize> {
        self.unzipBlockRange(dest, 0, src, 0, length)
    }
    pub fn unzipBlockRange(
        &mut self,
        dest: &mut [u8],
        dest_offset: usize,
        src: &[u8],
        src_offset: usize,
        length: usize,
    ) -> io::Result<usize> {
        let block = src
            .get(src_offset..)
            .and_then(|tail| tail.get(..length))
            .ok_or_else(bounds)?;
        for (index, expected) in C::GZIP_BLOCK_PREAMBLE[..4].iter().enumerate() {
            if block.get(index).ok_or_else(|| {
                io::Error::new(ErrorKind::UnexpectedEof, "BufferUnderflowException")
            })? != expected
            {
                return Err(invalid("Invalid GZIP header"));
            }
        }
        // The Java reader skips MTIME, XFL, OS and the subfield identifier.
        if block
            .get(10..12)
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "BufferUnderflowException"))?
            != C::GZIP_XLEN.to_le_bytes()
        {
            return Err(invalid("Invalid GZIP header"));
        }
        let size = block
            .get(C::BLOCK_LENGTH_OFFSET..C::BLOCK_HEADER_LENGTH)
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "BufferUnderflowException"))?;
        if usize::from(u16::from_le_bytes([size[0], size[1]])) + 1 != length {
            return Err(invalid("GZIP blocksize disagreement"));
        }
        let footer = length - C::BLOCK_FOOTER_LENGTH;
        let compressed = block
            .get(C::BLOCK_HEADER_LENGTH..footer)
            .ok_or_else(bounds)?;
        let crc = u32::from_le_bytes(block[footer..footer + 4].try_into().unwrap());
        let expected = u32::from_le_bytes(block[footer + 4..].try_into().unwrap()) as usize;
        let output = dest
            .get_mut(dest_offset..)
            .and_then(|dst| dst.get_mut(..expected))
            .ok_or_else(bounds)?;
        // Some inflaters use wide stores beyond total_out. Publish just
        // the bytes the decoder reports and preserve the tail of a supplied
        // buffer even for an overstated member length.
        self.scratch.resize(expected, 0);
        let written = self.inflate_member(compressed, expected)?;
        output[..written].copy_from_slice(&self.scratch[..written]);
        if self.check_crcs && crc32fast::hash(output) != crc {
            return Err(invalid("CRC mismatch"));
        }
        Ok(expected)
    }

    fn inflate_member(&mut self, compressed: &[u8], expected: usize) -> io::Result<usize> {
        // Try the optional one-shot codec only on complete members. A caller's
        // custom inflater always wins. Route rejected streams through the
        // streaming decoder to keep error handling identical in both builds.
        #[cfg(feature = "bgzf-libdeflate")]
        if let Some(decoder) = self.native.as_mut() {
            if let Ok(written) = decoder.deflate_decompress(compressed, &mut self.scratch) {
                return Ok(written);
            }
        }
        self.inflater.reset(false);
        let status = self
            .inflater
            .decompress(compressed, &mut self.scratch, FlushDecompress::None)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        // HTSJDK 5.0.0's default LibdeflateInflater returns the requested
        // length for a completed member. If ISIZE was overstated the prefix
        // is decoded, the rest of the caller's destination remains unchanged
        // and an enabled CRC check covers the entire requested range.
        if self.inflater.total_out() != expected as u64 && status != flate2::Status::StreamEnd {
            return Err(invalid("Did not inflate expected amount"));
        }
        Ok(self.inflater.total_out() as usize)
    }
}
