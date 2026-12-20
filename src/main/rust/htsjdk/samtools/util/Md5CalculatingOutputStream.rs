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

//! Calculate MD5 as bytes are passed to an output stream. As in HTSJDK,
//! explicitly close the stream before reading the digest or its sidecar.
#![allow(non_snake_case)]

use super::md5_calculating_input_stream::Md5Digest;
use std::{
    io::{self, Write},
    path::Path,
};

pub struct Md5CalculatingOutputStream<W: Write> {
    output: Option<W>,
    close_action: Option<fn(&mut W) -> io::Result<()>>,
    digest: Md5Digest,
}

impl<W: Write> Md5CalculatingOutputStream<W> {
    /// Java's Path and File overloads both accept an optional digest path.
    /// Closing a native writer flushes it and releases the owned handle.
    pub fn new(output: W, digest_file: Option<&Path>) -> Self {
        Self {
            output: Some(output),
            close_action: None,
            digest: Md5Digest::new(digest_file),
        }
    }

    /// For writers with additional close semantics, such as a BGZF encoder,
    /// delegate close to the supplied method before finalizing the digest.
    pub fn withCloseAction(
        output: W,
        digest_file: Option<&Path>,
        close: fn(&mut W) -> io::Result<()>,
    ) -> Self {
        Self {
            close_action: Some(close),
            ..Self::new(output, digest_file)
        }
    }

    fn output(&mut self) -> io::Result<&mut W> {
        self.output
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }

    /// Java updates the digest before delegating the write, even on failure.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.digest.update(bytes);
        self.output()?.write_all(bytes)
    }

    pub fn writeByte(&mut self, byte: i32) -> io::Result<()> {
        self.write(&[byte as u8])
    }

    pub fn writeRange(&mut self, bytes: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let data = bytes
            .get(offset as usize..)
            .and_then(|tail| tail.get(..length as usize))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Input buffer too short"))?;
        self.write(data)
    }

    pub fn md5(&self) -> io::Result<&str> {
        self.digest.hash(
            "Attempting to access md5 digest before the entire file is written!  Call close first.",
        )
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.close_with_context(false)
    }

    pub(crate) fn close_with_context(&mut self, qualify_error: bool) -> io::Result<()> {
        if let Some(close) = self.close_action {
            close(self.output()?)?;
        } else if let Some(output) = self.output.as_mut() {
            output.flush()?;
            self.output = None;
        }
        self.digest.finish(
            "Calling close on Md5CalculatingOutputStream twice!",
            qualify_error,
        )
    }

    pub fn flush(&mut self) -> io::Result<()> {
        match self.output.as_mut() {
            Some(output) => output.flush(),
            None => Ok(()),
        }
    }
}

impl<W: Write> Write for Md5CalculatingOutputStream<W> {
    /// A partial native write hashes only the accepted prefix. The caller
    /// can then retry the remaining bytes without counting them twice.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.output()?.write(bytes)?;
        let prefix = bytes
            .get(..count)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid write count"))?;
        self.digest.update(prefix);
        Ok(count)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        Self::write(self, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
