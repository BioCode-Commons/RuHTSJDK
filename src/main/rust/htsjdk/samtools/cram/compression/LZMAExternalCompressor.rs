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

//! HTSJDK's CRAM LZMA method stores an XZ stream using LZMA2. A single
//! stream is read, even when another XZ member follows it in the input.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::ExternalCompressor;
use crate::htsjdk::samtools::{util::RuntimeIOException, SAMException};
use lzma_rust2::{XzOptions, XzReader, XzWriter};
use std::{
    borrow::Cow,
    fmt,
    io::{self, ErrorKind, Read, Write},
};

#[derive(Clone, Copy, Debug, Default)]
pub struct LZMAExternalCompressor;
impl LZMAExternalCompressor {
    pub const fn new() -> Self {
        Self
    }
    // See EQH-CRAM-AHEAD. Read through the end of the member, including
    // its integrity check. One extra output byte disproves a prediction.
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn predict(data: &[u8], size: usize) -> io::Result<Vec<u8>> {
        Self::decode(data, Some(size))
    }

    fn decode(data: &[u8], limit: Option<usize>) -> io::Result<Vec<u8>> {
        if limit.is_some() && !single_block(data) {
            return Err(ErrorKind::Unsupported.into());
        }
        check_header(data)?;
        let mut decoder = XzReader::new(data, false);
        let mut decoded = Vec::new();
        match limit {
            Some(size) => decoder.take(size as u64 + 1).read_to_end(&mut decoded),
            None => decoder.read_to_end(&mut decoded),
        }
        .map_err(|cause| match cause.kind() {
            ErrorKind::UnexpectedEof => copy_error(end_of_file()),
            _ => copy_error(cause),
        })?;
        if limit.is_some_and(|size| decoded.len() != size) {
            return Err(ErrorKind::Unsupported.into());
        }
        Ok(decoded)
    }
}
impl ExternalCompressor for LZMAExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        _context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        // XzWriter 0.15.8 only opens the first block on a nonempty
        // write. Calling finish before that emits a broken index. Emit
        // one empty LZMA2 block with an 8 MiB dictionary and CRC64.
        if data.is_empty() {
            const EMPTY_XZ: &[u8; 56] = b"\xfd7zXZ\x00\x00\x04\xe6\xd6\xb4\x46\
                \x02\x00\x21\x01\x16\x00\x00\x00\x74\x2f\xe5\xa3\
                \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
                \x00\x01\x15\x00\x3f\x53\x33\x17\
                \x1f\xb6\xf3\x7d\x01\x00\x00\x00\x00\x04YZ";
            return Ok(Cow::Borrowed(EMPTY_XZ));
        }
        // XZCompressorOutputStream uses preset six with a CRC64 check.
        let mut encoder =
            XzWriter::new(Vec::new(), XzOptions::with_preset(6)).map_err(stream_error)?;
        encoder.write_all(data).map_err(stream_error)?;
        encoder.finish().map(Cow::Owned).map_err(stream_error)
    }
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        Self::decode(data, None).map(Cow::Owned)
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::LZMA)
    }
    fn codec(&self) -> Option<(Method, i32)> {
        Some((Method::LZMA, <dyn ExternalCompressor>::NO_COMPRESSION_ARG))
    }
}
impl fmt::Display for LZMAExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Method::LZMA, f)
    }
}

fn stream_error(cause: io::Error) -> io::Error {
    io::Error::new(cause.kind(), RuntimeIOException::withCause(cause))
}
fn copy_error(cause: io::Error) -> io::Error {
    let message = "Exception copying stream";
    io::Error::new(
        cause.kind(),
        SAMException::withMessageAndCause(message, cause),
    )
}
fn end_of_file() -> io::Error {
    let class = "java.io.EOFException";
    io::Error::new(ErrorKind::UnexpectedEof, SAMException::classOnly(class))
}
fn unusable(class: &'static str, message: impl Into<String>) -> io::Error {
    let cause = SAMException::withClassName(class, message);
    stream_error(io::Error::new(ErrorKind::InvalidData, cause))
}

/// SingleXZInputStream reads all twelve header bytes at construction.
/// Later read errors instead pass through HTSJDK's stream-copy wrapper.
fn check_header(data: &[u8]) -> io::Result<()> {
    let header = data
        .first_chunk::<12>()
        .ok_or_else(|| stream_error(end_of_file()))?;
    if !header.starts_with(b"\xfd7zXZ\0") {
        let class = "org.tukaani.xz.XZFormatException";
        return Err(unusable(class, "Input is not in the XZ format"));
    }
    if crc32fast::hash(&header[6..8]).to_le_bytes() != header[8..12] {
        let class = "org.tukaani.xz.CorruptedInputException";
        return Err(unusable(class, "XZ Stream Header is corrupt"));
    }
    let class = "org.tukaani.xz.UnsupportedOptionsException";
    if header[6] != 0 || header[7] & 0xf0 != 0 {
        return Err(unusable(class, "Unsupported options in XZ Stream Header"));
    }
    if !matches!(header[7], 0 | 1 | 4 | 10) {
        let message = format!("Unsupported Check ID {}", header[7]);
        return Err(unusable(class, message));
    }
    Ok(())
}

// XzReader allocates from each filter header and the index count. Locate
// the index by walking the actual LZMA2 chunks, independently of the footer.
// Only accept a single LZMA2 filter with a dictionary of at most 8 MiB.
// XzReader itself still checks the entire stream.
fn single_block(data: &[u8]) -> bool {
    let Some([2, 0, 0x21, 1, 0..=22]) = data.get(12..17) else {
        return false;
    };
    let check = match data[7] {
        0 => 0,
        1 => 4,
        4 => 8,
        10 => 32,
        _ => return false,
    };
    let mut position = 24; // Stream header and twelve-byte block header
    while let Some(&control) = data.get(position) {
        let length_at = match control {
            0 => {
                let index = (position + 1).next_multiple_of(4) + check;
                return data.get(index..index + 2) == Some(&[0, 1]);
            }
            1 | 2 => position + 1,
            128.. => position + 3,
            _ => return false,
        };
        let Some(length) = data.get(length_at..).and_then(<[u8]>::first_chunk::<2>) else {
            return false;
        };
        position = length_at
            + 2
            + usize::from(control >= 192)
            + usize::from(u16::from_be_bytes(*length))
            + 1;
    }
    false
}
