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
use super::super::{SAMException, SAMFormatException};
use super::zip::{intel_inflater, InflaterFactory, LibdeflateInflater, RejectedBlock};
use super::{heap_limit, BlockCompressedStreamConstants as C, RuntimeIOException};
use crate::htsjdk::samtools::cram::thrown;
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
    default: bool,
    intel: bool,
    rejected: Option<RejectedBlock>,
}
struct Size {
    expected: usize,
    written: usize,
}
/// Where the data of a member go. They are decoded into a buffer of the
/// gunzipper first. Decoders write a few bytes more than they report, and a
/// block of another size than stated must not lose what it had there.
enum Target<'a> {
    Range(&'a mut [u8], usize),
    /// The two buffers change places, which saves a copy.
    Block(&'a mut Vec<u8>),
}
impl Target<'_> {
    fn bytes(&mut self, size: usize) -> Option<&mut [u8]> {
        match self {
            Self::Range(bytes, start) => bytes.get_mut(*start..)?.get_mut(..size),
            Self::Block(bytes) => bytes.get_mut(..size),
        }
    }
    fn accept(&mut self, decoded: &mut Vec<u8>, written: usize) {
        match self {
            Self::Block(bytes) if bytes.len() == written && decoded.len() == written => {
                std::mem::swap(*bytes, decoded);
            }
            _ => self.keep(&decoded[..written]),
        }
    }
    fn keep(&mut self, data: &[u8]) {
        if let Some(bytes) = self.bytes(data.len()) {
            bytes.copy_from_slice(data);
        }
    }
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        SAMFormatException::withMessage(message),
    )
}
#[derive(Debug)]
pub(crate) struct DataFormatException(String);
#[allow(non_snake_case)]
impl DataFormatException {
    pub(super) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
    pub(crate) fn getClassName(&self) -> &'static str {
        "java.util.zip.DataFormatException"
    }
    pub(crate) fn getMessage(&self) -> &str {
        &self.0
    }
}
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
fn unchecked(class: &'static str, message: impl Into<String>) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        SAMException::withClassName(class, message),
    )
}
fn bounds() -> io::Error {
    thrown::index(ErrorKind::InvalidInput)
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
            default: factory.is_default(),
            intel: factory.is_intel(),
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
        let target = Target::Range(dest, dest_offset);
        self.unzip_range(target, src, src_offset, length, false)
            .map(|size| size.expected)
    }
    /// Upper limit of what a member of `length` bytes can hold. DEFLATE needs
    /// two bits for its longest match of 258 bytes.
    pub(super) fn largest(length: usize) -> usize {
        length * 4 * 258
    }
    /// The number of bytes that the member holds. It is below the ISIZE if an
    /// overstated one was accepted. `dest` has the size that ISIZE states, or
    /// [`Self::largest`] if that is less. The missing bytes count as zeros.
    pub(super) fn unzip(
        &mut self,
        dest: &mut Vec<u8>,
        src: &[u8],
        length: usize,
    ) -> io::Result<usize> {
        let size = self.unzip_range(Target::Block(dest), src, 0, length, true);
        if self.scratch.capacity() > C::MAX_COMPRESSED_BLOCK_SIZE {
            self.scratch = Vec::new();
        }
        size.map(|size| size.written)
    }
    /// Not to be decoded ahead with libdeflate alone.
    pub(super) fn is_stricter(&self, block: &[u8]) -> bool {
        let data = C::BLOCK_HEADER_LENGTH..block.len() - C::BLOCK_FOOTER_LENGTH;
        self.intel && Self::is_stricter_intel(&block[data], block.ends_with(&[0; 4]))
    }
    /// A member without data can define a code that has the end of the block as its only symbol.
    /// libdeflate then takes every bit for it. Nearly all such members are the terminator.
    fn is_stricter_intel(compressed: &[u8], empty: bool) -> bool {
        empty && compressed != [3, 0] || intel_inflater::is_stricter(compressed)
    }
    fn unzip_range(
        &mut self,
        mut target: Target<'_>,
        src: &[u8],
        src_offset: usize,
        length: usize,
        cut: bool,
    ) -> io::Result<Size> {
        let block = src
            .get(src_offset..)
            .and_then(|tail| tail.get(..length))
            .ok_or_else(bounds)?;
        for (index, expected) in C::GZIP_BLOCK_PREAMBLE[..4].iter().enumerate() {
            if block
                .get(index)
                .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?
                != expected
            {
                return Err(invalid("Invalid GZIP header"));
            }
        }
        // The Java reader skips MTIME, XFL, OS and the subfield identifier.
        if block
            .get(10..12)
            .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?
            != C::GZIP_XLEN.to_le_bytes()
        {
            return Err(invalid("Invalid GZIP header"));
        }
        let size = block
            .get(C::BLOCK_LENGTH_OFFSET..C::BLOCK_HEADER_LENGTH)
            .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?;
        if usize::from(u16::from_le_bytes([size[0], size[1]])) + 1 != length {
            return Err(invalid("GZIP blocksize disagreement"));
        }
        let expected = u32::from_le_bytes(block[length - 4..].try_into().unwrap()) as usize;
        let held = if cut {
            expected.min(Self::largest(length))
        } else {
            expected
        };
        let footer = length - C::BLOCK_FOOTER_LENGTH;
        // The stated block length can leave less than nothing for the data.
        let compressed = block.get(C::BLOCK_HEADER_LENGTH..footer);
        if compressed.is_none() && self.intel {
            return Err(thrown::array_index(
                ErrorKind::InvalidData,
                "Length value is less than zero",
            ));
        }
        if compressed.is_none() && expected > 0 {
            return Err(data_error(format!(
                "offset={}, length=-{}, array.length={}",
                src_offset + C::BLOCK_HEADER_LENGTH,
                C::BLOCK_HEADER_LENGTH - footer,
                src.len()
            )));
        }
        let compressed = compressed.unwrap_or_default();
        self.check_target(&mut target, compressed, held)?;
        let written = self.inflate_member(compressed, &mut target, held, expected, block)?;
        if written > 0 {
            target.accept(&mut self.scratch, written);
        }
        if self.check_crcs {
            let output = target
                .bytes(held)
                .ok_or_else(|| thrown::array_range(ErrorKind::InvalidInput))?;
            let crc = u32::from_le_bytes(block[footer..footer + 4].try_into().unwrap());
            let mut found = crc32fast::Hasher::new();
            found.update(output);
            let mut missing = expected - held;
            while missing > 0 {
                let zeros = &[0; 4096][..missing.min(4096)];
                found.update(zeros);
                missing -= zeros.len();
            }
            if found.finalize() != crc {
                return Err(invalid("CRC mismatch"));
            }
        }
        Ok(Size { expected, written })
    }

    /// Each inflater looks at its arguments in an order and with words of its own.
    fn check_target(
        &self,
        target: &mut Target<'_>,
        compressed: &[u8],
        size: usize,
    ) -> io::Result<()> {
        if target.bytes(size).is_some() {
            if self.intel && compressed.is_empty() {
                return Err(unchecked(
                    "java.lang.NullPointerException",
                    "Input buffer is null",
                ));
            }
            return Ok(());
        }
        match target {
            _ if self.intel => Err(thrown::array_index(
                ErrorKind::InvalidInput,
                "Length value exceeds permissible range",
            )),
            // It returns before it looks at the place for the data.
            _ if self.default && (size == 0 || compressed.is_empty()) => Ok(()),
            Target::Range(bytes, start) if self.default => Err(data_error(format!(
                "offset={start}, length={}, array.length={}",
                size as i32,
                bytes.len()
            ))),
            _ => Err(bounds()),
        }
    }

    /// Decode into `scratch`, which gets the size that the member states, or
    /// more than it can hold. Returns the number of bytes that the member holds.
    /// After an error the target has what the inflater has written by then.
    fn inflate_member(
        &mut self,
        compressed: &[u8],
        target: &mut Target<'_>,
        size: usize,
        expected: usize,
        block: &[u8],
    ) -> io::Result<usize> {
        if self.rejected.is_none() && !self.intel {
            if size == 0 && (self.default || compressed.is_empty()) {
                return Ok(0);
            }
            if compressed.is_empty() {
                return Err(invalid("Did not inflate expected amount"));
            }
        }
        if self.scratch.len() != size {
            if self.scratch.capacity() < size {
                heap_limit::zeroed(&mut self.scratch, size)?;
            }
            self.scratch.resize(size, 0);
        }
        if let Some(rejected) = self.rejected {
            return self.inflate_reporting(compressed, block, rejected);
        }
        if self.intel {
            return self.inflate_like_intel(compressed, target, expected);
        }
        // Like HTSJDK's LibdeflateInflater, report the requested length for a
        // completed member. If ISIZE is overstated, the rest of the
        // destination keeps what it had, and an enabled CRC check covers the
        // entire range.
        #[cfg(feature = "libdeflate")]
        if let Some(result) = self.inflater.nativeBlock(compressed, &mut self.scratch) {
            use libdeflater::DecompressionError as E;
            return result.map_err(|e| {
                // It fills the array itself and does not say how far it came.
                if let Some(output) = target.bytes(size) {
                    let _ = self.inflater.nativeBlock(compressed, output);
                }
                data_error(
                    match e {
                        E::BadData => "Invalid or corrupt compressed data",
                        E::InsufficientSpace => "Output buffer too small for decompressed data",
                    }
                    .to_owned(),
                )
            });
        }
        let (written, status) = self.inflate_stream(compressed);
        let status = status.map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
        if written != size && status != flate2::Status::StreamEnd {
            return Err(invalid("Did not inflate expected amount"));
        }
        Ok(written)
    }

    /// Streaming decoder of a caller or of a build without libdeflate.
    fn inflate_stream(&mut self, compressed: &[u8]) -> (usize, io::Result<flate2::Status>) {
        self.inflater.reset(false);
        let status = self
            .inflater
            .decompress(compressed, &mut self.scratch, FlushDecompress::None);
        (self.inflater.total_out() as usize, status)
    }

    /// Decode with libdeflate, if it finds a complete member of this size.
    #[cfg(feature = "libdeflate")]
    fn inflate_exactly(&mut self, compressed: &[u8]) -> bool {
        let size = self.scratch.len();
        let result = self.inflater.nativeBlock(compressed, &mut self.scratch);
        matches!(result, Some(Ok(n)) if n == size)
    }
    #[cfg(not(feature = "libdeflate"))]
    fn inflate_exactly(&mut self, compressed: &[u8]) -> bool {
        let (written, status) = self.inflate_stream(compressed);
        written == self.scratch.len() && matches!(status, Ok(flate2::Status::StreamEnd))
    }

    fn inflate_like_intel(
        &mut self,
        compressed: &[u8],
        target: &mut Target<'_>,
        expected: usize,
    ) -> io::Result<usize> {
        let stricter = Self::is_stricter_intel(compressed, expected == 0);
        if !stricter && self.inflate_exactly(compressed) {
            return Ok(expected);
        }
        let bytes = match intel_inflater::inflate(compressed, self.scratch.len()) {
            Ok(bytes) => bytes,
            Err((e, bytes)) => {
                target.keep(&bytes);
                return Err(unchecked("java.lang.RuntimeException", e.to_string()));
            }
        };
        if bytes.len() != expected {
            target.keep(&bytes);
            return Err(invalid("Did not inflate expected amount"));
        }
        self.scratch = bytes;
        Ok(expected)
    }

    fn inflate_reporting(
        &mut self,
        compressed: &[u8],
        block: &[u8],
        rejected: RejectedBlock,
    ) -> io::Result<usize> {
        let size = self.scratch.len();
        if compressed.is_empty() {
            return Err(data_error(rejected(block)));
        }
        if size == 0 || self.inflate_exactly(compressed) {
            return Ok(size);
        }
        // The reporting inflater stops at the requested length or the end of
        // the member. Only a decode failure invokes the callback.
        let (written, status) = self.inflate_stream(compressed);
        if written == size {
            return Ok(size);
        }
        Err(if matches!(status, Ok(flate2::Status::StreamEnd)) {
            invalid("Did not inflate expected amount")
        } else {
            data_error(rejected(block))
        })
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
