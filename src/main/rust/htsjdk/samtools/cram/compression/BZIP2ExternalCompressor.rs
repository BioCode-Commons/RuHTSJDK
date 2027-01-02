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

//! A single BZIP2 member with 900 kB blocks. Compressing a CRAM data
//! series does not add an outer gzip or XZ wrapper.
#![allow(non_snake_case)]
use super::super::structure::{block::BlockCompressionMethod as Method, CRAMCodecModelContext};
use super::ExternalCompressor;
use crate::htsjdk::samtools::{util::RuntimeIOException, SAMException};
use bzip2::{bufread::BzDecoder, write::BzEncoder, Compression};
use std::{
    borrow::Cow,
    fmt,
    io::{self, ErrorKind, Read, Write},
};

#[cfg(feature = "scoped-cram-bzip2")]
type Encoder = fn(&[u8]) -> Vec<u8>;

#[cfg(feature = "scoped-cram-bzip2")]
thread_local! {
    static OVERRIDE: std::cell::Cell<Option<Encoder>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BZIP2ExternalCompressor;
impl BZIP2ExternalCompressor {
    pub const fn new() -> Self {
        Self
    }

    /// Change only synchronous CRAM BZIP2 writes on the calling thread.
    /// The caller must supply a complete member encoder. Restoration also
    /// applies to nested calls and unwinding.
    #[cfg(feature = "scoped-cram-bzip2")]
    pub fn with_encoder<T>(encoder: fn(&[u8]) -> Vec<u8>, operation: impl FnOnce() -> T) -> T {
        struct Restore(Option<Encoder>);
        impl Drop for Restore {
            fn drop(&mut self) {
                OVERRIDE.set(self.0);
            }
        }
        let _restore = Restore(OVERRIDE.replace(Some(encoder)));
        operation()
    }
}

impl ExternalCompressor for BZIP2ExternalCompressor {
    fn compress<'a>(
        &self,
        data: &'a [u8],
        _context: Option<&CRAMCodecModelContext>,
    ) -> io::Result<Cow<'a, [u8]>> {
        #[cfg(feature = "scoped-cram-bzip2")]
        if let Some(encode) = OVERRIDE.get() {
            return Ok(Cow::Owned(encode(data)));
        }
        let mut encoder = BzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(data).map_err(copy_error)?;
        encoder.finish().map(Cow::Owned).map_err(stream_error)
    }
    fn uncompress<'a>(&self, data: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
        // Apache Commons Compress parses the member header and first
        // block before HTSJDK starts copying the uncompressed stream.
        if !data.starts_with(b"BZh") {
            return Err(invalid_header("Stream is not in the BZip2 format"));
        }
        if !matches!(data.get(3), Some(b'1'..=b'9')) {
            return Err(invalid_header("BZip2 block size is invalid"));
        }
        let marker = data.get(4..10).ok_or_else(truncated)?;
        const BLOCK: &[u8] = b"\x31\x41\x59\x26\x53\x59";
        const END: &[u8] = b"\x17\x72\x45\x38\x50\x90";
        if marker != BLOCK && marker != END {
            return Err(invalid_header("Bad block header"));
        }

        // Commons Compress stops at the end of the first member.
        let mut decoder = BzDecoder::new(data);
        let mut decoded = Vec::new();
        if let Err(error) = decoder.read_to_end(&mut decoded) {
            if !decoded.is_empty() {
                return Err(copy_error(error));
            }
            if error.kind() == ErrorKind::UnexpectedEof {
                return Err(truncated());
            }
            if marker == END {
                return Err(invalid_header("BZip2 CRC error"));
            }
            return Err(stream_error(error));
        }
        Ok(Cow::Owned(decoded))
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::BZIP2)
    }
}
impl fmt::Display for BZIP2ExternalCompressor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&Method::BZIP2, f)
    }
}
fn stream_error(cause: io::Error) -> io::Error {
    io::Error::new(cause.kind(), RuntimeIOException::withCause(cause))
}
fn copy_error(cause: io::Error) -> io::Error {
    io::Error::new(
        cause.kind(),
        SAMException::withMessageAndCause("Exception copying stream", cause),
    )
}
fn invalid_header(message: &'static str) -> io::Error {
    stream_error(io::Error::new(ErrorKind::InvalidData, message))
}
fn truncated() -> io::Error {
    stream_error(io::Error::new(
        ErrorKind::UnexpectedEof,
        "Unexpected end of stream",
    ))
}
