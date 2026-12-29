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
    heap_limit,
    zip::{DeflaterFactory, InflaterFactory},
    BlockCompressedStreamConstants as C, DataFormatException,
};
use crate::htsjdk::samtools::{cram::thrown, SAMException};
use flate2::{FlushDecompress, Status};
use std::{cell::Cell, fmt, io};

thread_local! {
    static SHORT_MEMBER: Cell<bool> = const { Cell::new(false) };
}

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
        let start = format.header_size();
        if output.len() < start + TRAILER {
            return Err(overflow());
        }
        output[..HEADER].copy_from_slice(&C::GZIP_BLOCK_PREAMBLE[..HEADER]);
        match format {
            GzipFormat::GZIP => output[3] = 0,
            GzipFormat::BGZF => {
                output[HEADER..C::BLOCK_LENGTH_OFFSET]
                    .copy_from_slice(&C::GZIP_BLOCK_PREAMBLE[HEADER..]);
                output[C::BLOCK_LENGTH_OFFSET..start].fill(0);
            }
        }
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
        if length > output.len() {
            return Err(overflow());
        }
        output[trailer..trailer + 4].copy_from_slice(&crc32fast::hash(input).to_le_bytes());
        output[trailer + 4..length].copy_from_slice(&(input.len() as u32).to_le_bytes());
        if format == GzipFormat::BGZF {
            output[C::BLOCK_LENGTH_OFFSET..start]
                .copy_from_slice(&((length - 1) as u16).to_le_bytes());
        }
        Ok(length)
    }

    /// If the member holds fewer bytes than its ISIZE, HTSJDK accepts it, because its
    /// LibdeflateInflater reports the requested length after every success. The missing
    /// bytes are zeros, except for some that libdeflate leaves behind the data.
    pub fn decompress(&mut self, input: &[u8]) -> io::Result<Vec<u8>> {
        // HTSJDK allocates the output first.
        if let Some(size) = input.last_chunk().map(|size| i32::from_le_bytes(*size)) {
            if size < 0 {
                return Err(thrown::argument(
                    io::ErrorKind::InvalidData,
                    format!("capacity < 0: ({size} < 0)"),
                ));
            }
        }
        let frame = Frame::parse(input)?;
        let size = frame.size as usize;
        // Grow only as valid bytes are produced, even with an untrusted ISIZE.
        let mut result = Vec::with_capacity(size.min(C::MAX_COMPRESSED_BLOCK_SIZE));
        let held = self.inflate(&frame, size, |bytes| result.extend_from_slice(bytes))?;
        if held < size {
            heap_limit::check(size)?;
            // The bytes that the member holds stay, whatever the second decoding does.
            result
                .try_reserve_exact(size - held)
                .map_err(|_| heap_limit::exhausted())?;
            result.resize(size, 0);
            self.inflate_short(&frame, &mut result);
        }
        self.verify(&frame, &result)?;
        Ok(result)
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// Short members require a heap check and set a flag on the reader thread.
    /// Leave those to the ordered reader, even when CRC verification is off.
    pub(crate) fn complete_member(&mut self, input: &[u8], expected: usize) -> io::Result<Vec<u8>> {
        let frame = Frame::parse(input)?;
        let mut result = Vec::with_capacity(expected);
        if self.inflate(&frame, expected, |bytes| result.extend_from_slice(bytes))? != expected {
            return Err(io::ErrorKind::Unsupported.into());
        }
        self.verify(&frame, &result)?;
        Ok(result)
    }

    /// Supply exactly the member's uncompressed size, otherwise the result is an ISIZE
    /// mismatch. Use a subslice for a larger backing buffer. If the member holds fewer
    /// bytes than its ISIZE, the rest of the slice keeps what it had, except for some bytes
    /// that libdeflate leaves behind the data. The result is the ISIZE also then.
    pub fn decompressInto(&mut self, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let frame = Frame::parse(input)?;
        let mut pos = 0;
        let held = self.inflate(&frame, output.len(), |bytes| {
            output[pos..pos + bytes.len()].copy_from_slice(bytes);
            pos += bytes.len();
        })?;
        if held < output.len() {
            self.inflate_short(&frame, output);
        }
        self.verify(&frame, output)?;
        Ok(output.len())
    }

    /// Whether `decompress` or `decompressInto` has accepted a member with fewer bytes than
    /// its ISIZE on this thread since the last call.
    pub(crate) fn takeShortMember() -> bool {
        SHORT_MEMBER.take()
    }

    /// Decode once more, in place. libdeflate leaves other bytes closely behind the data, and
    /// so it does in HTSJDK. They are not always the same, but if the data repeat, as qualities
    /// and names do, they are so more often than zeros are.
    fn inflate_short(&mut self, frame: &Frame<'_>, output: &mut [u8]) {
        SHORT_MEMBER.set(true);
        #[cfg(feature = "libdeflate")]
        let _ = self.inflater.nativeBlock(frame.payload, output);
        #[cfg(not(feature = "libdeflate"))]
        let _ = (frame, output);
    }

    fn verify(&self, frame: &Frame<'_>, output: &[u8]) -> io::Result<()> {
        if self.check_crcs {
            let actual = crc32fast::hash(output);
            if actual != frame.crc {
                return Err(thrown::state(
                    io::ErrorKind::InvalidData,
                    format!(
                        "GZIP CRC32 mismatch: expected {:08x}, got {actual:08x}",
                        frame.crc
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Returns the number of bytes that the member holds.
    fn inflate(
        &mut self,
        frame: &Frame<'_>,
        limit: usize,
        mut accept: impl FnMut(&[u8]),
    ) -> io::Result<usize> {
        let mismatch = |found: usize| {
            Err(thrown::state(
                io::ErrorKind::InvalidData,
                format!("GZIP ISIZE mismatch: expected {}, got {found}", frame.size),
            ))
        };
        let agrees = limit as i64 == i64::from(frame.size);
        // HTSJDK never returns from this.
        if limit > 0 && frame.payload.is_empty() {
            return mismatch(0);
        }
        // ISIZE is untrusted. Grow the output only after the native decoder
        // has filled the current allocation. A valid short block needs one pass.
        #[cfg(feature = "libdeflate")]
        if limit != 0 {
            let mut cap = limit.min(C::MAX_COMPRESSED_BLOCK_SIZE);
            loop {
                self.scratch.resize(cap, 0);
                match self.inflater.nativeBlock(frame.payload, &mut self.scratch) {
                    None => break,
                    Some(Ok(n)) => {
                        accept(&self.scratch[..n]);
                        return if agrees { Ok(n) } else { mismatch(limit) };
                    }
                    Some(Err(libdeflater::DecompressionError::InsufficientSpace))
                        if cap < limit =>
                    {
                        cap = cap.saturating_mul(2).min(limit);
                    }
                    Some(Err(libdeflater::DecompressionError::InsufficientSpace)) => {
                        return Err(damaged(TOO_SMALL));
                    }
                    Some(Err(_)) => return Err(damaged(CORRUPT)),
                }
            }
        }
        self.inflater.reset(false);
        self.scratch.resize(C::MAX_COMPRESSED_BLOCK_SIZE, 0);
        let mut total = 0;
        let mut ended = limit == 0;
        while !ended {
            let offset = self.inflater.total_in() as usize;
            // Behind the last byte that has a place, look for the end or for more data.
            let capacity = self.scratch.len().min((limit - total).max(1));
            let status = self
                .inflater
                .decompress(
                    &frame.payload[offset..],
                    &mut self.scratch[..capacity],
                    FlushDecompress::None,
                )
                .map_err(|_| damaged(CORRUPT))?;
            let n = self.inflater.total_out() as usize - total;
            ended = status == Status::StreamEnd;
            let stuck = !ended && n == 0 && self.inflater.total_in() as usize == offset;
            // As libdeflate, accept short data only if they are complete.
            if n > limit - total {
                return Err(damaged(TOO_SMALL));
            }
            if stuck {
                return Err(damaged(CORRUPT));
            }
            accept(&self.scratch[..n]);
            total += n;
        }
        if agrees {
            Ok(total)
        } else {
            mismatch(limit)
        }
    }
}

fn overflow() -> io::Error {
    thrown::overflow(io::ErrorKind::WriteZero)
}

/// The words of the native library behind HTSJDK.
const CORRUPT: &str = "Invalid or corrupt compressed data";
const TOO_SMALL: &str = "Output buffer too small for decompressed data";
fn damaged(reason: &str) -> io::Error {
    let cause = DataFormatException::new(reason);
    let error = SAMException::withMessageAndCause("Error inflating GZIP data", cause)
        .ofClass("java.lang.IllegalStateException");
    io::Error::new(io::ErrorKind::InvalidData, error)
}

struct Frame<'a> {
    payload: &'a [u8],
    size: i32,
    crc: u32,
}

impl<'a> Frame<'a> {
    fn parse(input: &'a [u8]) -> io::Result<Self> {
        if input.len() < HEADER + TRAILER {
            return Err(thrown::argument(
                io::ErrorKind::InvalidData,
                "Input too small to be a valid GZIP block",
            ));
        }
        if input[..3] != C::GZIP_BLOCK_PREAMBLE[..3] {
            return Err(thrown::argument(
                io::ErrorKind::InvalidData,
                "Invalid GZIP header",
            ));
        }
        let flags = input[3];
        let mut start = HEADER;
        let check = |n: usize| {
            if n > input.len() {
                Err(thrown::argument(
                    io::ErrorKind::InvalidData,
                    format!("newPosition > limit: ({n} > {})", input.len()),
                ))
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
                    .ok_or_else(|| thrown::underflow(io::ErrorKind::InvalidData))?
                    + 1;
            }
        }
        if flags & 2 != 0 {
            start = check(start + 2)?;
        }
        let footer = input.len() - TRAILER;
        let payload = input.get(start..footer).ok_or_else(|| {
            thrown::argument(
                io::ErrorKind::InvalidData,
                "Invalid GZIP block: no room for deflated data and trailer",
            )
        })?;
        let crc = u32::from_le_bytes(input[footer..footer + 4].try_into().unwrap());
        let size = i32::from_le_bytes(input[footer + 4..].try_into().unwrap());
        Ok(Self { payload, size, crc })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_bytes_of_a_member_are_zeros() {
        let mut codec = GzipCodec::new();
        let mut member = codec.compress(&[7; 1000]).unwrap();
        assert_eq!(codec.decompress(&member).unwrap(), [7; 1000]);
        assert!(!GzipCodec::takeShortMember());

        let size = member.len() - 4;
        member[size..].copy_from_slice(&1500u32.to_le_bytes());
        let bytes = codec.decompress(&member).unwrap();
        assert!(GzipCodec::takeShortMember() && !GzipCodec::takeShortMember());
        assert_eq!((bytes.len(), &bytes[..1000]), (1500, &[7; 1000][..]));
        // libdeflate leaves other bytes closely behind the data.
        assert_eq!(bytes[1100..], [0; 400]);

        let mut bytes = [1; 1500];
        assert_eq!(codec.decompressInto(&member, &mut bytes).unwrap(), 1500);
        assert_eq!(
            (&bytes[..1000], &bytes[1100..]),
            (&[7; 1000][..], &[1; 400][..])
        );

        // Longer than stated, cut off, and without any data.
        member[size..].copy_from_slice(&999u32.to_le_bytes());
        assert!(codec.decompress(&member).is_err());
        member[size..].copy_from_slice(&1500u32.to_le_bytes());
        for length in [HEADER + 1, HEADER] {
            member.drain(length..member.len() - TRAILER);
            assert!(codec.decompress(&member).is_err());
        }
    }
}
