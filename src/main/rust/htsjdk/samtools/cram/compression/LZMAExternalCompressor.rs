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
        check_header(data)?;
        let mut decoder = XzReader::new(data, false);
        let mut decoded = Vec::new();
        decoder.read_to_end(&mut decoded).map_err(|cause| {
            io::Error::new(
                cause.kind(),
                SAMException::withMessageAndCause("Exception copying stream", cause),
            )
        })?;
        Ok(Cow::Owned(decoded))
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::LZMA)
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
fn header_error(message: &'static str, kind: ErrorKind) -> io::Error {
    io::Error::new(
        kind,
        RuntimeIOException::withMessageAndCause(message, io::Error::from(kind)),
    )
}

/// SingleXZInputStream reads all twelve header bytes at construction.
/// Later read errors instead pass through HTSJDK's stream-copy wrapper.
fn check_header(data: &[u8]) -> io::Result<()> {
    let Some(header) = data.first_chunk::<12>() else {
        return Err(header_error(
            "java.io.EOFException",
            ErrorKind::UnexpectedEof,
        ));
    };
    if !header.starts_with(b"\xfd7zXZ\0") {
        return Err(header_error(
            "org.tukaani.xz.XZFormatException: Input is not in the XZ format",
            ErrorKind::InvalidData,
        ));
    }
    if crc32fast::hash(&header[6..8]).to_le_bytes() != header[8..12] {
        return Err(header_error(
            "org.tukaani.xz.CorruptedInputException: XZ Stream Header is corrupt",
            ErrorKind::InvalidData,
        ));
    }
    if header[6] != 0 || header[7] & 0xf0 != 0 {
        return Err(header_error(
            "org.tukaani.xz.UnsupportedOptionsException: Unsupported XZ Stream Features",
            ErrorKind::InvalidData,
        ));
    }
    if !matches!(header[7], 0 | 1 | 4 | 10) {
        let message = format!(
            "org.tukaani.xz.UnsupportedOptionsException: Unsupported Check ID {}",
            header[7]
        );
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            RuntimeIOException::withMessageAndCause(
                message,
                io::Error::from(ErrorKind::InvalidData),
            ),
        ));
    }
    Ok(())
}
