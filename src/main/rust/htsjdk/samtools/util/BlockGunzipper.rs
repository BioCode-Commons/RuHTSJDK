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
#[path = "IntelInflater.rs"]
mod intel_inflater;
use super::super::SAMFormatException;
use super::zip::{InflaterFactory, InflaterMode, LibdeflateInflater};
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
    mode: InflaterMode,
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
    pub(crate) fn withInflaterFactory(factory: InflaterFactory) -> Self {
        Self {
            inflater: factory.makeInflater(true),
            scratch: Vec::new(),
            check_crcs: false,
            mode: factory.mode,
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
        let capacity = dest.len().checked_sub(dest_offset);
        // GKL copies its decoded prefix before reporting a bad symbol or
        // lookback. HTSJDK also checks the reported length after that copy.
        let mut prefix = 0;
        let decoded = self.decode_block(block, capacity, &mut prefix);
        let written = decoded.as_ref().map_or(prefix, |&(count, _)| count);
        if written != 0 {
            dest[dest_offset..dest_offset + written].copy_from_slice(&self.scratch[..written]);
        }
        let (_, crc) = decoded?;
        let expected = self.scratch.len();
        let output = &dest[dest_offset..dest_offset + expected];
        self.verify_crc(output, crc)?;
        Ok(expected)
    }

    // A stream owns the destination, so hand off the decoded buffer itself
    // instead of copying every byte into a second 64 KiB buffer. The previous
    // block becomes scratch for the next call. An overstated ISIZE retains
    // the old tail only when Java would reuse the same-length destination.
    pub(super) fn unzip_owned(
        &mut self,
        previous: Vec<u8>,
        block: &[u8],
        size: usize,
    ) -> io::Result<Vec<u8>> {
        let (written, crc) = self.decode_block(block, Some(size), &mut 0)?;
        if written < size {
            let tail = &mut self.scratch[written..];
            if previous.len() == size {
                tail.copy_from_slice(&previous[written..]);
            } else {
                tail.fill(0);
            }
        }
        self.verify_crc(&self.scratch, crc)?;
        Ok(std::mem::replace(&mut self.scratch, previous))
    }

    pub(in crate::htsjdk::samtools) fn intel_error_message(
        error: &io::Error,
    ) -> Option<&'static str> {
        error
            .get_ref()?
            .downcast_ref::<intel_inflater::InflateError>()
            .map(|e| e.0)
    }

    pub(super) fn checks_crc(&self) -> bool {
        self.check_crcs
    }

    pub(super) fn verify_crc(&self, output: &[u8], crc: u32) -> io::Result<()> {
        if self.check_crcs && crc32fast::hash(output) != crc {
            return Err(invalid("CRC mismatch"));
        }
        Ok(())
    }

    pub(super) fn validate_header(block: &[u8]) -> io::Result<()> {
        let length = block.len();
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
        Ok(())
    }

    fn decode_block(
        &mut self,
        block: &[u8],
        capacity: Option<usize>,
        failure_prefix: &mut usize,
    ) -> io::Result<(usize, u32)> {
        Self::validate_header(block)?;
        let footer = block.len() - C::BLOCK_FOOTER_LENGTH;
        let crc = u32::from_le_bytes(block[footer..footer + 4].try_into().unwrap());
        let expected = u32::from_le_bytes(block[footer + 4..].try_into().unwrap()) as usize;
        // The default Java LibdeflateInflater returns zero immediately
        // when its output length is zero, even for an empty or malformed
        // terminal member. Header and optional CRC checks still apply.
        if matches!(self.mode, InflaterMode::Libdeflate) && expected == 0 {
            if capacity.is_none() {
                return Err(bounds());
            }
            self.scratch.clear();
            return Ok((0, crc));
        }
        if footer < C::BLOCK_HEADER_LENGTH && matches!(self.mode, InflaterMode::Intel) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "java.lang.ArrayIndexOutOfBoundsException: Length value is less than zero",
            ));
        }
        let compressed = block
            .get(C::BLOCK_HEADER_LENGTH..footer)
            .ok_or_else(bounds)?;
        if capacity.is_none_or(|len| len < expected) {
            return Err(bounds());
        }
        // Some inflaters use wide stores beyond total_out. Publish just
        // the bytes the decoder reports and preserve the tail of a supplied
        // buffer even for an overstated member length.
        self.scratch.resize(expected, 0);
        let written = self.inflate_member(compressed, block, failure_prefix)?;
        if matches!(self.mode, InflaterMode::Reporting(_) | InflaterMode::Intel)
            && written != expected
        {
            if matches!(self.mode, InflaterMode::Intel) {
                *failure_prefix = written;
            }
            return Err(invalid("Did not inflate expected amount"));
        }
        Ok((written, crc))
    }

    fn inflate_member(
        &mut self,
        compressed: &[u8],
        block: &[u8],
        failure_prefix: &mut usize,
    ) -> io::Result<usize> {
        let expected = self.scratch.len();
        if compressed.is_empty() && matches!(self.mode, InflaterMode::Intel) {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "java.lang.NullPointerException: Input buffer is null",
            ));
        }
        if let InflaterMode::Reporting(rejected) = self.mode {
            if compressed.is_empty() {
                return Err(data_error(rejected(block)));
            }
            if expected == 0 {
                return Ok(0);
            }
        }
        // Java's default libdeflate stream must finish. A streaming retry
        // can fill the output without reaching the end of a damaged member.
        // The separate reporting factory emulates Intel GKL, which can stop
        // at the requested prefix and uses its callback for rejected blocks.
        #[cfg(feature = "libdeflate")]
        if matches!(self.mode, InflaterMode::Libdeflate) && compressed.is_empty() {
            return Err(invalid("Did not inflate expected amount"));
        }
        #[cfg(feature = "libdeflate")]
        if let Some(result) = self.inflater.nativeBlock(compressed, &mut self.scratch) {
            match result {
                Ok(written) => return Ok(written),
                Err(error) if matches!(self.mode, InflaterMode::Libdeflate) => {
                    use libdeflater::DecompressionError;
                    let message = match error {
                        DecompressionError::BadData => "Invalid or corrupt compressed data",
                        DecompressionError::InsufficientSpace => {
                            "Output buffer too small for decompressed data"
                        }
                    };
                    return Err(data_error(message.into()));
                }
                Err(_) => {}
            }
        }
        if matches!(self.mode, InflaterMode::Intel) {
            return intel_inflater::inflate(compressed, &mut self.scratch).map_err(
                |(count, error)| {
                    *failure_prefix = count;
                    error
                },
            );
        }
        self.inflater.reset(false);
        let status = self
            .inflater
            .decompress(compressed, &mut self.scratch, FlushDecompress::None);
        let written = self.inflater.total_out() as usize;
        if let InflaterMode::Reporting(rejected) = self.mode {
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

#[cfg(test)]
mod intel_output_tests {
    use super::{BlockGunzipper, InflaterFactory};

    fn member(raw: &[u8], expected: u32) -> Vec<u8> {
        let mut block = vec![31, 139, 8, 4, 0, 0, 0, 0, 0, 255, 6, 0, 66, 67, 2, 0];
        block.extend_from_slice(&((raw.len() + 25) as u16).to_le_bytes());
        block.extend_from_slice(raw);
        block.extend_from_slice(&0u32.to_le_bytes());
        block.extend_from_slice(&expected.to_le_bytes());
        block
    }

    #[test]
    fn length_failure_publishes_only_the_decoded_prefix() {
        let mut g = BlockGunzipper::withInflaterFactory(InflaterFactory::forIntelCompatibility());
        let block = member(&[1, 3, 0, 252, 255, 65, 66, 67], 6);
        let mut out = [0x9a; 11];
        let error = g
            .unzipBlockRange(&mut out, 2, &block, 0, block.len())
            .unwrap_err();
        assert_eq!(error.to_string(), "Did not inflate expected amount");
        assert_eq!(&out[2..5], b"ABC");
        assert!(out[..2].iter().chain(&out[5..]).all(|&b| b == 0x9a));
        let mut short = [0x7b; 2];
        assert!(g
            .unzipBlockRange(&mut short, 4, &block, 0, block.len())
            .is_err());
        assert_eq!(short, [0x7b; 2]);
    }
}
