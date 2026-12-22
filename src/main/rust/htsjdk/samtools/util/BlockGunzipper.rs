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
use super::zip::{InflaterFactory, LibdeflateInflater, RejectedBlock};
use super::{BlockCompressedStreamConstants as C, RuntimeIOException};
use flate2::FlushDecompress;
use std::{
    io::{self, ErrorKind},
    sync::RwLock,
};

static FACTORY: RwLock<InflaterFactory> = RwLock::new(InflaterFactory::new());
pub struct BlockGunzipper {
    inflater: LibdeflateInflater,
    scratch: Vec<u8>,
    check_crcs: bool,
    rejected: Option<RejectedBlock>,
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        SAMFormatException::withMessage(message),
    )
}
#[derive(Debug)]
struct DataFormatException(String);
impl std::fmt::Display for DataFormatException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DataFormatException {}

fn data_error(message: String) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        RuntimeIOException::withMessageAndCause(
            format!("java.util.zip.DataFormatException: {message}"),
            DataFormatException(message),
        ),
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
            scratch: Vec::new(),
            check_crcs: false,
            rejected: factory.rejectedBlock(),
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
        let written = self.inflate_member(compressed, block)?;
        if self.rejected.is_some() && written != expected {
            return Err(invalid("Did not inflate expected amount"));
        }
        output[..written].copy_from_slice(&self.scratch[..written]);
        if self.check_crcs && crc32fast::hash(output) != crc {
            return Err(invalid("CRC mismatch"));
        }
        Ok(expected)
    }

    fn inflate_member(&mut self, compressed: &[u8], block: &[u8]) -> io::Result<usize> {
        let expected = self.scratch.len();
        if let Some(rejected) = self.rejected {
            if compressed.is_empty() {
                return Err(data_error(rejected(block)));
            }
            if expected == 0 {
                return Ok(0);
            }
        }
        // Caller-supplied inflaters and rejected members use the streaming
        // decoder for compatible diagnostics.
        #[cfg(feature = "libdeflate")]
        if let Some(Ok(written)) = self.inflater.nativeBlock(compressed, &mut self.scratch) {
            return Ok(written);
        }
        self.inflater.reset(false);
        let status = self
            .inflater
            .decompress(compressed, &mut self.scratch, FlushDecompress::None);
        let written = self.inflater.total_out() as usize;
        if let Some(rejected) = self.rejected {
            // The reporting inflater stops at the requested length or the
            // end of the member. Only a decode failure invokes the callback.
            if written == expected || matches!(status, Ok(flate2::Status::StreamEnd)) {
                return Ok(written);
            }
            return Err(data_error(rejected(block)));
        }
        let status = status.map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        // HTSJDK 5.0.0's default LibdeflateInflater returns the requested
        // length for a completed member. If ISIZE was overstated the prefix
        // is decoded, the rest of the caller's destination remains unchanged
        // and an enabled CRC check covers the entire requested range.
        if written != expected && status != flate2::Status::StreamEnd {
            return Err(invalid("Did not inflate expected amount"));
        }
        Ok(written)
    }
}
