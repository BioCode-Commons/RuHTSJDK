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

/// Restoration also applies to nested calls and unwinding.
#[cfg(feature = "scoped-cram-bzip2")]
fn with<T>(encoder: Option<Encoder>, operation: impl FnOnce() -> T) -> T {
    struct Restore(Option<Encoder>);
    impl Drop for Restore {
        fn drop(&mut self) {
            OVERRIDE.set(self.0);
        }
    }
    let _restore = Restore(OVERRIDE.replace(encoder));
    operation()
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BZIP2ExternalCompressor;
impl BZIP2ExternalCompressor {
    pub const fn new() -> Self {
        Self
    }

    /// Change only CRAM BZIP2 writes that are made on the calling thread, also if the pool
    /// compresses their containers. The caller must supply a complete member encoder. Restoration
    /// also applies to nested calls and unwinding.
    #[cfg(feature = "scoped-cram-bzip2")]
    pub fn with_encoder<T>(encoder: fn(&[u8]) -> Vec<u8>, operation: impl FnOnce() -> T) -> T {
        with(Some(encoder), operation)
    }

    // Equivalence: EQH-CRAM-POOL
    /// A job that compresses with the encoder of the thread that submits it, whichever thread
    /// runs it and whatever that one is doing.
    pub(crate) fn inherit<T>(job: impl FnOnce() -> T) -> impl FnOnce() -> T {
        #[cfg(feature = "scoped-cram-bzip2")]
        let job = {
            let encoder = OVERRIDE.get();
            move || with(encoder, job)
        };
        job
    }

    // See EQH-CRAM-AHEAD. Read through the end of the member, including
    // its integrity check. One extra output byte disproves a prediction.
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn predict(data: &[u8], size: usize) -> io::Result<Vec<u8>> {
        Self::decode(data, Some(size))
    }

    fn decode(data: &[u8], limit: Option<usize>) -> io::Result<Vec<u8>> {
        // Apache Commons Compress parses the member header and first
        // block before HTSJDK starts copying the uncompressed stream.
        if !data.starts_with(b"BZh") {
            return Err(invalid_header("Stream is not in the BZip2 format"));
        }
        if !matches!(data.get(3), Some(b'1'..=b'9')) {
            return Err(invalid_header("BZip2 block size is invalid"));
        }
        let marker = data
            .get(4..10)
            .ok_or_else(|| stream_error(end_of_stream()))?;
        const BLOCK: &[u8] = b"\x31\x41\x59\x26\x53\x59";
        const END: &[u8] = b"\x17\x72\x45\x38\x50\x90";
        if marker != BLOCK && marker != END {
            return Err(invalid_header("Bad block header"));
        }

        // Commons Compress stops at the end of the first member.
        let mut decoder = BzDecoder::new(data);
        let mut decoded = Vec::new();
        if let Err(error) = match limit {
            Some(size) => decoder.take(size as u64 + 1).read_to_end(&mut decoded),
            None => decoder.read_to_end(&mut decoded),
        } {
            let cut = error.kind() == ErrorKind::UnexpectedEof;
            let error = if cut { end_of_stream() } else { error };
            if !decoded.is_empty() {
                return Err(copy_error(error));
            }
            if cut {
                return Err(stream_error(error));
            }
            if marker == END {
                return Err(invalid_header("BZip2 CRC error"));
            }
            return Err(stream_error(error));
        }
        if limit.is_some_and(|size| decoded.len() != size) {
            return Err(ErrorKind::Unsupported.into());
        }
        Ok(decoded)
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
        Self::decode(data, None).map(Cow::Owned)
    }
    fn getMethod(&self) -> io::Result<Method> {
        Ok(Method::BZIP2)
    }
    fn codec(&self) -> Option<(Method, i32)> {
        Some((Method::BZIP2, <dyn ExternalCompressor>::NO_COMPRESSION_ARG))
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
    let message = message.to_owned();
    stream_error(RuntimeIOException::checked(ErrorKind::InvalidData, message))
}
fn end_of_stream() -> io::Error {
    let message = "Unexpected end of stream".to_owned();
    RuntimeIOException::checked(ErrorKind::UnexpectedEof, message)
}
