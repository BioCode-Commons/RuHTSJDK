/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! MD5 of the bytes returned by a sequence of reads. Closing the stream
//! finalizes the bytes already consumed, even if the caller stopped before EOF.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::{
    cram::io::{CramInput, InputStreamUtils},
    seekablestream::SeekableStream,
};
use md5::{Digest, Md5};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// The input and output wrappers share the same padded, lowercase MD5 format.
/// The completed value remains available if creating the digest file fails.
pub(super) struct Md5Digest {
    state: Md5,
    file: Option<PathBuf>,
    hash: Option<String>,
}

impl Md5Digest {
    pub(super) fn new(file: Option<&Path>) -> Self {
        Self {
            state: Md5::new(),
            file: file.map(Path::to_owned),
            hash: None,
        }
    }

    pub(super) fn update(&mut self, bytes: &[u8]) {
        self.state.update(bytes);
    }

    pub(super) fn hash(&self, before_close: &'static str) -> io::Result<&str> {
        self.hash
            .as_deref()
            .ok_or_else(|| io::Error::other(before_close))
    }

    pub(super) fn finish(&mut self, repeated_close: &'static str) -> io::Result<()> {
        if self.hash.is_some() {
            return Err(io::Error::other(repeated_close));
        }
        let bytes = std::mem::take(&mut self.state).finalize();
        let hash = self.hash.insert(format!("{bytes:x}"));
        if let Some(path) = &self.file {
            File::create(path)
                .and_then(|mut file| file.write_all(hash.as_bytes()))
                .map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        super::RuntimeIOException::withMessageAndCause(
                            format!("{}: {e}", path.display()),
                            e,
                        ),
                    )
                })?;
        }
        Ok(())
    }
}

pub struct Md5CalculatingInputStream<'a> {
    input: Box<dyn CramInput + 'a>,
    digest: Md5Digest,
}

impl<'a> Md5CalculatingInputStream<'a> {
    /// Use an HTSJDK input or a byte slice. Pass None to omit the digest file.
    pub fn new(input: impl CramInput + 'a, digest_file: Option<&Path>) -> Self {
        Self {
            input: Box::new(input),
            digest: Md5Digest::new(digest_file),
        }
    }

    /// Native Read does not expose availability. This adapter reports zero,
    /// as Java InputStream does when no estimate is available.
    pub fn fromReader(input: impl Read + 'a, digest_file: Option<&Path>) -> Self {
        Self::new(InputStreamUtils::fromReader(input), digest_file)
    }

    pub fn fromSeekable(input: impl SeekableStream + 'a, digest_file: Option<&Path>) -> Self {
        Self::new(InputStreamUtils::fromSeekable(input), digest_file)
    }

    pub fn read(&mut self) -> io::Result<i32> {
        let byte = self.input.read_byte()?;
        if byte != -1 {
            self.digest.update(&[byte as u8]);
        }
        Ok(byte)
    }

    pub fn readBuffer(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
        let count = self.input.read_bytes(buffer)?;
        self.record(buffer, 0, count)
    }

    pub fn readRange(&mut self, buffer: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        let count = self.input.read_range(buffer, offset, length)?;
        self.record(buffer, offset, count)
    }

    fn record(&mut self, buffer: &[u8], offset: i32, count: i32) -> io::Result<i32> {
        if count != -1 {
            let data = buffer
                .get(offset as usize..)
                .and_then(|bytes| bytes.get(..count as usize))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid read count"))?;
            self.digest.update(data);
        }
        Ok(count)
    }

    pub fn md5(&self) -> io::Result<&str> {
        self.digest.hash(
            "Attempting to access md5 digest before the entire file is read!  Call close first.",
        )
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.input.close_input()?;
        self.digest.finish("MD5InputStream is already closed!")
    }

    pub const fn markSupported(&self) -> bool {
        false
    }

    pub fn mark(&mut self, _read_limit: i32) -> io::Result<()> {
        Err(unsupported("mark"))
    }

    pub fn reset(&mut self) -> io::Result<()> {
        Err(unsupported("reset"))
    }

    pub fn skip(&mut self, _n: i64) -> io::Result<i64> {
        Err(unsupported("skip"))
    }

    pub fn available(&self) -> io::Result<i32> {
        self.input.available_bytes()
    }
}

fn unsupported(method: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{method}() is not supported by the MD5CalculatingInputStream"),
    )
}

impl CramInput for Md5CalculatingInputStream<'_> {
    fn read_byte(&mut self) -> io::Result<i32> {
        self.read()
    }

    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        self.readBuffer(data)
    }

    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.readRange(data, offset, length)
    }

    fn available_bytes(&self) -> io::Result<i32> {
        self.available()
    }

    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        self.skip(length)
    }

    fn mark_supported(&self) -> bool {
        self.markSupported()
    }

    fn mark_input(&mut self, limit: i32) -> io::Result<()> {
        self.mark(limit)
    }

    fn reset_input(&mut self) -> io::Result<()> {
        self.reset()
    }

    fn close_input(&mut self) -> io::Result<()> {
        self.close()
    }
}

impl Read for Md5CalculatingInputStream<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        Ok(self.readBuffer(dst)?.max(0) as usize)
    }
}
