/*
 * The MIT License
 *
 * Copyright (c) 2024 The Broad Institute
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

//! Reusable single-member GZIP and BGZF codec. Slices correspond to the
//! active ranges in Java ByteBuffers. The Into methods return the number
//! of bytes written to the beginning of the supplied output slice.
#![allow(non_snake_case)]

use super::zip::{LibdeflateDeflater, LibdeflateInflater};
use super::{
    zip::{DeflaterFactory, InflaterFactory},
    BlockCompressedStreamConstants as C,
};
use flate2::{FlushDecompress, Status};
use std::{fmt, io};

const HEADER: usize = 10;
const TRAILER: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum GzipFormat {
    GZIP,
    BGZF,
}
impl GzipFormat {
    pub const fn values() -> [Self; 2] {
        [Self::GZIP, Self::BGZF]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::GZIP => "GZIP",
            Self::BGZF => "BGZF",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|f| f.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.util.GzipCodec.Format.{name}"))
    }
    fn header_size(self) -> usize {
        match self {
            Self::GZIP => HEADER,
            Self::BGZF => C::BLOCK_HEADER_LENGTH,
        }
    }
}
impl fmt::Display for GzipFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub struct GzipCodec {
    deflater: LibdeflateDeflater,
    inflater: LibdeflateInflater,
    check_crcs: bool,
    scratch: Vec<u8>,
}

impl Default for GzipCodec {
    fn default() -> Self {
        Self::new()
    }
}

impl GzipCodec {
    pub fn new() -> Self {
        Self::withCompressionLevel(C::DEFAULT_COMPRESSION_LEVEL)
            .expect("The HTSJDK default compression level is valid")
    }

    pub fn withCompressionLevel(level: i32) -> Result<Self, &'static str> {
        Self::withStrategy(level, 0)
    }

    /// Accept the Java DEFAULT_STRATEGY, FILTERED and HUFFMAN_ONLY hints.
    /// The native backend chooses its own strategy at the requested level.
    pub fn withStrategy(level: i32, strategy: i32) -> Result<Self, &'static str> {
        Self::withFactories(
            level,
            strategy,
            DeflaterFactory::new(),
            InflaterFactory::new(),
        )
    }

    pub fn withFactories(
        level: i32,
        strategy: i32,
        deflater_factory: DeflaterFactory,
        inflater_factory: InflaterFactory,
    ) -> Result<Self, &'static str> {
        let deflater = deflater_factory.makeDeflater(level, true)?;
        if !(0..=2).contains(&strategy) {
            return Err("IllegalArgumentException");
        }
        Ok(Self {
            deflater,
            inflater: inflater_factory.makeInflater(true),
            check_crcs: false,
            scratch: Vec::new(),
        })
    }

    pub fn setCheckCrcs(&mut self, check: bool) {
        self.check_crcs = check;
    }

    pub fn compress(&mut self, input: &[u8]) -> io::Result<Vec<u8>> {
        self.compressWithFormat(input, GzipFormat::GZIP)
    }

    pub fn compressWithFormat(&mut self, input: &[u8], format: GzipFormat) -> io::Result<Vec<u8>> {
        let overhead = (input.len() / 16000 + 1) * 5 + 256 + format.header_size() + TRAILER;
        let length = input.len().checked_add(overhead).ok_or_else(overflow)?;
        let mut result = vec![0; length];
        let count = self.compressIntoWithFormat(input, &mut result, format)?;
        result.truncate(count);
        Ok(result)
    }

    pub fn compressInto(&mut self, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        self.compressIntoWithFormat(input, output, GzipFormat::GZIP)
    }

    /// For a valid BGZF block the caller must keep both the encoded and
    /// uncompressed lengths within 64 KiB. This low-level API writes a single
    /// member and, like Java, narrows the encoded size to a 16-bit BSIZE.
    pub fn compressIntoWithFormat(
        &mut self,
        input: &[u8],
        output: &mut [u8],
        format: GzipFormat,
    ) -> io::Result<usize> {
        let start = Self::writeHeader(output, format)?;
        self.deflater.reset();
        self.deflater.finish();
        let compressed = self.deflater.deflate(input, &mut output[start..])?;
        // HTSJDK can retry the same short slice forever. Stop if a complete
        // member cannot fit in the supplied buffer.
        if !self.deflater.finished() {
            return Err(overflow());
        }
        let trailer = start + compressed;
        let length = trailer + TRAILER;
        // ByteBuffer.putInt commits the CRC before attempting ISIZE.
        if trailer + 4 > output.len() {
            return Err(overflow());
        }
        output[trailer..trailer + 4].copy_from_slice(&crc32fast::hash(input).to_le_bytes());
        if length > output.len() {
            return Err(overflow());
        }
        output[trailer + 4..length].copy_from_slice(&(input.len() as u32).to_le_bytes());
        if format == GzipFormat::BGZF {
            output[C::BLOCK_LENGTH_OFFSET..start]
                .copy_from_slice(&((length - 1) as u16).to_le_bytes());
        }
        Ok(length)
    }

    fn writeHeader(output: &mut [u8], format: GzipFormat) -> io::Result<usize> {
        let size = format.header_size();
        let mut header = [0; C::BLOCK_HEADER_LENGTH];
        header[..C::BLOCK_LENGTH_OFFSET].copy_from_slice(&C::GZIP_BLOCK_PREAMBLE);
        if format == GzipFormat::GZIP {
            header[3] = 0;
        }
        if output.len() < size {
            // ByteBuffer.putInt and putShort leave an incomplete field
            // untouched while all previous fields remain visible.
            let committed = match output.len() {
                5..=7 => 4, // MTIME
                11 => 10,   // XLEN
                15 => 14,   // SLEN
                17 => 16,   // BSIZE
                n => n,
            };
            output[..committed].copy_from_slice(&header[..committed]);
            return Err(overflow());
        }
        output[..size].copy_from_slice(&header[..size]);
        Ok(size)
    }

    pub fn decompress(&mut self, input: &[u8]) -> io::Result<Vec<u8>> {
        let frame = Frame::parse(input)?;
        let size = usize::try_from(frame.size)
            .map_err(|_| invalid(format!("capacity < 0: ({} < 0)", frame.size)))?;
        // Grow only as valid bytes are produced, even with an untrusted ISIZE.
        let mut result = Vec::with_capacity(size.min(C::MAX_COMPRESSED_BLOCK_SIZE));
        self.inflate(frame, size, |bytes| result.extend_from_slice(bytes))?;
        Ok(result)
    }

    /// Supply exactly the member's uncompressed size. The default HTSJDK
    /// LibdeflateInflater reports the full remaining destination length on
    /// success. An oversized slice therefore receives the payload, followed
    /// by an ISIZE mismatch. Use a subslice for a larger backing buffer.
    pub fn decompressInto(&mut self, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let frame = Frame::parse(input)?;
        let mut pos = 0;
        self.inflate(frame, output.len(), |bytes| {
            output[pos..pos + bytes.len()].copy_from_slice(bytes);
            pos += bytes.len();
        })
    }

    fn inflate(
        &mut self,
        frame: Frame<'_>,
        limit: usize,
        mut accept: impl FnMut(&[u8]),
    ) -> io::Result<usize> {
        // ISIZE is untrusted. Grow the output only after the native decoder
        // has filled the current allocation. A valid short block needs one pass.
        #[cfg(feature = "libdeflate")]
        if limit != 0 && !frame.payload.is_empty() {
            let mut cap = limit.min(C::MAX_COMPRESSED_BLOCK_SIZE);
            loop {
                self.scratch.resize(cap, 0);
                match self.inflater.nativeBlock(frame.payload, &mut self.scratch) {
                    None => break,
                    Some(Ok(n)) => {
                        let result = &self.scratch[..n];
                        accept(result);
                        if limit as i64 != i64::from(frame.size) {
                            return Err(invalid(format!(
                                "GZIP ISIZE mismatch: expected {}, got {limit}",
                                frame.size
                            )));
                        }
                        // An overstated ISIZE must never supply uninitialized
                        // bytes from a previously decoded member.
                        if n != limit {
                            return Err(invalid(format!(
                                "GZIP ISIZE mismatch: expected {}, got {n}",
                                frame.size
                            )));
                        }
                        if self.check_crcs {
                            let actual = crc32fast::hash(result);
                            if actual != frame.crc {
                                return Err(invalid(format!(
                                    "GZIP CRC32 mismatch: expected {:08x}, got {actual:08x}",
                                    frame.crc
                                )));
                            }
                        }
                        return Ok(n);
                    }
                    Some(Err(libdeflater::DecompressionError::InsufficientSpace))
                        if cap < limit =>
                    {
                        cap = cap.saturating_mul(2).min(limit);
                    }
                    Some(Err(_)) => return Err(invalid("Error inflating GZIP data")),
                }
            }
        }
        self.inflater.reset(false);
        self.scratch.resize(C::MAX_COMPRESSED_BLOCK_SIZE, 0);
        let mut checksum = crc32fast::Hasher::new();
        let mut total = 0;
        while total < limit {
            let offset = self.inflater.total_in() as usize;
            let capacity = self.scratch.len().min(limit - total);
            let status = self
                .inflater
                .decompress(
                    &frame.payload[offset..],
                    &mut self.scratch[..capacity],
                    FlushDecompress::None,
                )
                .map_err(|_| invalid("Error inflating GZIP data"))?;
            let n = self.inflater.total_out() as usize - total;
            if n > 0 {
                let bytes = &self.scratch[..n];
                accept(bytes);
                if self.check_crcs {
                    checksum.update(bytes);
                }
                total += n;
            }
            if status == Status::StreamEnd
                || (n == 0 && self.inflater.total_in() as usize == offset)
            {
                break;
            }
        }
        // Match LibdeflateInflater.inflate(byte[], off, len), which returns
        // len on successful decompression. Only the actual payload was copied.
        // Keep detecting truncated members whose output never reached ISIZE.
        let reported = if total as i64 == i64::from(frame.size) {
            limit
        } else {
            total
        };
        if reported as i64 != i64::from(frame.size) {
            return Err(invalid(format!(
                "GZIP ISIZE mismatch: expected {}, got {reported}",
                frame.size
            )));
        }
        if self.check_crcs {
            let actual = checksum.finalize();
            if actual != frame.crc {
                return Err(invalid(format!(
                    "GZIP CRC32 mismatch: expected {:08x}, got {actual:08x}",
                    frame.crc
                )));
            }
        }
        Ok(total)
    }
}

fn overflow() -> io::Error {
    io::Error::new(io::ErrorKind::WriteZero, "BufferOverflowException")
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

struct Frame<'a> {
    payload: &'a [u8],
    size: i32,
    crc: u32,
}

impl<'a> Frame<'a> {
    fn parse(input: &'a [u8]) -> io::Result<Self> {
        if input.len() < HEADER + TRAILER {
            return Err(invalid("Input too small to be a valid GZIP block"));
        }
        if input[..3] != C::GZIP_BLOCK_PREAMBLE[..3] {
            return Err(invalid("Invalid GZIP header"));
        }
        let flags = input[3];
        let mut start = HEADER;
        let check = |n: usize| {
            if n > input.len() {
                Err(invalid(format!(
                    "newPosition > limit: ({n} > {})",
                    input.len()
                )))
            } else {
                Ok(n)
            }
        };
        if flags & 4 != 0 {
            let xlen = u16::from_le_bytes([input[start], input[start + 1]]);
            start = check(start + 2 + usize::from(xlen))?;
        }
        for flag in [8, 16] {
            if flags & flag != 0 {
                start += input[start..]
                    .iter()
                    .position(|&c| c == 0)
                    .ok_or_else(|| invalid("BufferUnderflowException"))?
                    + 1;
            }
        }
        if flags & 2 != 0 {
            start = check(start + 2)?;
        }
        let footer = input.len() - TRAILER;
        let payload = input
            .get(start..footer)
            .ok_or_else(|| invalid("Invalid GZIP block: no room for deflated data and trailer"))?;
        let crc = u32::from_le_bytes(input[footer..footer + 4].try_into().unwrap());
        let size = i32::from_le_bytes(input[footer + 4..].try_into().unwrap());
        Ok(Self { payload, size, crc })
    }
}
