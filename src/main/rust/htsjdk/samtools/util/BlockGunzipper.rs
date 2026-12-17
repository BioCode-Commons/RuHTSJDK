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
use super::zip::{LibdeflateInflater, RejectedBlock};
use super::{zip::InflaterFactory, BlockCompressedStreamConstants as C, RuntimeIOException};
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
    // Set for a factory whose inflater reports the actual length.
    rejected: Option<RejectedBlock>,
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        SAMFormatException::withMessage(message),
    )
}

const TOO_SMALL: &str = "Output buffer too small for decompressed data";
const CORRUPT: &str = "Invalid or corrupt compressed data";

#[derive(Debug)]
struct DataFormatException(String);
impl std::fmt::Display for DataFormatException {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DataFormatException {}

fn data_error(message: impl Into<String>) -> io::Error {
    let message = message.into();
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
            rejected: factory.rejectedBlock(),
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
        let written = match self.rejected {
            None => self.inflate_member(compressed, expected)?,
            Some(rejected) => self
                .inflate_actual(compressed, expected)?
                .ok_or_else(|| data_error(rejected(block)))?,
        };
        output[..written].copy_from_slice(&self.scratch[..written]);
        if self.check_crcs && crc32fast::hash(output) != crc {
            return Err(invalid("CRC mismatch"));
        }
        Ok(expected)
    }

    /// The decoder stops at the requested length or at the end of the data.
    /// None: the data cannot be decoded up to either of them.
    fn inflate_actual(&mut self, input: &[u8], expected: usize) -> io::Result<Option<usize>> {
        if input.is_empty() {
            return Ok(None);
        }
        if expected == 0 {
            return Ok(Some(0));
        }
        self.scratch.resize(expected, 0);
        #[cfg(feature = "libdeflate")]
        if let Some(Ok(n)) = self.inflater.nativeBlock(input, &mut self.scratch) {
            return if n == expected {
                Ok(Some(n))
            } else {
                Err(invalid("Did not inflate expected amount"))
            };
        }
        self.inflater.reset(false);
        let status = self
            .inflater
            .decompress(input, &mut self.scratch, FlushDecompress::None);
        let written = self.inflater.total_out() as usize;
        if written == expected {
            return Ok(Some(written));
        }
        if matches!(status, Ok(flate2::Status::StreamEnd)) {
            return Err(invalid("Did not inflate expected amount"));
        }
        Ok(None)
    }

    fn inflate_member(&mut self, compressed: &[u8], expected: usize) -> io::Result<usize> {
        // HTSJDK's LibdeflateInflater skips inflation for either empty buffer.
        if expected == 0 {
            return Ok(0);
        }
        if compressed.is_empty() {
            return Err(invalid("Did not inflate expected amount"));
        }
        // Allow one extra byte only for the streaming decoder, to distinguish
        // output overflow from a truncated stream that exactly fills ISIZE.
        self.scratch.resize(expected + 1, 0);
        #[cfg(feature = "libdeflate")]
        if let Some(result) = self
            .inflater
            .nativeBlock(compressed, &mut self.scratch[..expected])
        {
            return result.map_err(|e| match e {
                libdeflater::DecompressionError::InsufficientSpace => data_error(TOO_SMALL),
                libdeflater::DecompressionError::BadData => data_error(CORRUPT),
            });
        }
        self.inflater.reset(false);
        let status = self
            .inflater
            .decompress(compressed, &mut self.scratch, FlushDecompress::None);
        let written = self.inflater.total_out() as usize;
        // A completed, shorter member still reports the requested length to
        // the caller. Only the actual prefix is copied before checking CRC.
        if matches!(status, Ok(flate2::Status::StreamEnd)) && written <= expected {
            return Ok(written);
        }
        if status.is_ok()
            && written == expected
            && self.inflater.total_in() == compressed.len() as u64
        {
            // libdeflate uses zero-filled lookahead at end of input. A pending
            // literal or match can overflow before it detects truncation.
            // Probe only to select the diagnostic, never to accept a member.
            let lookahead = [0; size_of::<usize>()];
            let _ = self
                .inflater
                .decompress(&lookahead, &mut [0], FlushDecompress::None);
        }
        Err(data_error(if self.inflater.total_out() > expected as u64 {
            TOO_SMALL
        } else {
            CORRUPT
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::util::{
        AsyncBlockCompressedInputStream, BinaryCodec, BlockCompressedInputStream,
    };
    use std::io::Cursor;

    // One final, uncompressed DEFLATE block containing "abc".
    const STORED: &[u8] = b"\x01\x03\x00\xfc\xffabc";

    fn member(payload: &[u8], size: u32) -> Vec<u8> {
        let length = C::BLOCK_HEADER_LENGTH + payload.len() + C::BLOCK_FOOTER_LENGTH;
        let mut block = C::GZIP_BLOCK_PREAMBLE.to_vec();
        block.extend_from_slice(&((length - 1) as u16).to_le_bytes());
        block.extend_from_slice(payload);
        block.extend_from_slice(&crc32fast::hash(b"abc").to_le_bytes());
        block.extend_from_slice(&size.to_le_bytes());
        block
    }

    fn assert_data_error(error: io::Error, message: &str) {
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        let exception = error
            .get_ref()
            .unwrap()
            .downcast_ref::<RuntimeIOException>()
            .unwrap();
        let expected = format!("java.util.zip.DataFormatException: {message}");
        assert_eq!(
            exception.getClassName(),
            "htsjdk.samtools.util.RuntimeIOException"
        );
        assert_eq!(exception.getMessage(), Some(expected.as_str()));
        assert_eq!(exception.getCause().unwrap().to_string(), message);
    }

    const SHORT_ISIZE: &str = "Output buffer too small for decompressed data";

    #[test]
    fn short_isize_fails_before_copy_or_crc() {
        let mut decoder = BlockGunzipper::new();
        for payload in [STORED, &STORED[..7]] {
            let block = member(payload, 2);
            for check in [false, true] {
                decoder.setCheckCrcs(check);
                let mut dest = [7; 5];
                let result = decoder.unzipBlockRange(&mut dest, 1, &block, 0, block.len());
                assert_data_error(result.unwrap_err(), SHORT_ISIZE);
                assert_eq!(dest, [7; 5]);
            }
        }
    }

    #[test]
    fn actual_length_decides_for_a_reporting_factory() {
        fn rejected(block: &[u8]) -> String {
            format!("member of {} bytes", block.len())
        }
        for factory in [
            InflaterFactory::new(),
            InflaterFactory::withFactory(|raw| flate2::Decompress::new(!raw)),
        ] {
            let factory = factory.reportingActualLength(rejected);
            let mut decoder = BlockGunzipper::withInflaterFactory(factory);
            let mut run = |payload: &[u8], size| {
                let block = member(payload, size);
                let mut dest = [7; 5];
                decoder
                    .unzipBlock(&mut dest, &block, block.len())
                    .map(|n| (n, dest))
            };
            assert_eq!(run(STORED, 3).unwrap(), (3, *b"abc\x07\x07"));
            assert_eq!(run(STORED, 2).unwrap(), (2, *b"ab\x07\x07\x07"));
            assert_eq!(run(STORED, 0).unwrap(), (0, [7; 5]));
            for size in [4, 5] {
                let error = run(STORED, size).unwrap_err();
                assert_eq!(error.to_string(), "Did not inflate expected amount");
            }
            // BTYPE 11 is reserved. An absent payload is no DEFLATE data.
            assert_data_error(run(&[7], 3).unwrap_err(), "member of 27 bytes");
            assert_data_error(run(&[], 0).unwrap_err(), "member of 26 bytes");
        }
    }

    #[test]
    fn full_output_requires_a_complete_member() {
        let mut decoder = BlockGunzipper::new();
        decoder.setCheckCrcs(true);
        let mut payload = STORED.to_vec();
        payload[0] = 0; // Clear BFINAL, then supply only part of the next block.
        payload.push(3);
        for len in [STORED.len(), payload.len()] {
            let block = member(&payload[..len], 3);
            let result = decoder.unzipBlock(&mut [0; 3], &block, block.len());
            assert_data_error(result.unwrap_err(), "Invalid or corrupt compressed data");
        }
    }

    #[test]
    fn zero_and_overstated_sizes_follow_libdeflate_inflater() {
        let mut decoder = BlockGunzipper::new();
        for (size, bytes) in [(0, [7; 4]), (4, *b"abc\x07")] {
            let block = member(STORED, size);
            let mut dest = [7; 4];
            decoder.setCheckCrcs(false);
            let count = decoder.unzipBlock(&mut dest, &block, block.len()).unwrap();
            assert_eq!(count, size as usize);
            assert_eq!(dest, bytes);
            decoder.setCheckCrcs(true);
            let result = decoder.unzipBlock(&mut dest, &block, block.len());
            assert_eq!(result.unwrap_err().to_string(), "CRC mismatch");
        }
    }

    #[test]
    fn binary_readers_preserve_middle_and_last_block_errors() {
        let good = member(STORED, 3);
        let bad = member(STORED, 2);
        for tail in [&good[..], &[]] {
            let data = [&good[..], &bad, tail, &C::EMPTY_GZIP_BLOCK].concat();
            let sync = BlockCompressedInputStream::new(data.as_slice());
            let deferred = AsyncBlockCompressedInputStream::new(Cursor::new(data.clone()));
            for mut codec in [
                BinaryCodec::fromInputStream(sync),
                BinaryCodec::fromCramInput(deferred),
            ] {
                let mut first = [0; 3];
                codec.readBytes(&mut first).unwrap();
                assert_eq!(&first, b"abc");
                assert_data_error(codec.readByte().unwrap_err(), SHORT_ISIZE);
            }
        }
    }
}
