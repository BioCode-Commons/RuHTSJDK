/*
 * The MIT License
 *
 * Copyright (c) 2011 The Broad Institute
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

//! Temporary streams use a single lazily selected compression policy for
//! both reading and writing. Snappy wraps the buffered byte stream.
//! Without the optional snappy feature the same API passes bytes through.
#![allow(non_snake_case)]

use super::{
    super::SAMException, nio::DeleteOnExitPathHook, SnappyInputStream, SnappyLoader,
    SnappyOutputStream,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        LazyLock,
    },
};

/// A temporary file, removed with this value or else at the end of the process.
pub(crate) struct TempFile(PathBuf);

impl TempFile {
    /// A new file that other users cannot read. `name` gets the number of the process and a
    /// number that no other file of the process has. An error comes with the path.
    pub(crate) fn create(
        directory: &Path,
        name: impl Fn(u32, usize) -> String,
    ) -> Result<(Self, File), (PathBuf, io::Error)> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(name(std::process::id(), id));
            match options.open(&path) {
                Ok(file) => {
                    let _ = DeleteOnExitPathHook::add(&path);
                    return Ok((Self(path), file));
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err((path, e)),
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if fs::remove_file(&self.0).map_or_else(|e| e.kind() == ErrorKind::NotFound, |_| true) {
            DeleteOnExitPathHook::forgetRemoved(&self.0);
        }
    }
}

static LOADER: LazyLock<SnappyLoader> = LazyLock::new(SnappyLoader::new);

pub enum TempInputStream<R: Read> {
    Plain(BufReader<R>),
    Snappy(SnappyInputStream<BufReader<R>>),
    Failed(SAMException),
}
impl<R: Read> Read for TempInputStream<R> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(reader) => reader.read(data),
            Self::Snappy(reader) => reader.read(data),
            Self::Failed(e) => Err(io::Error::other(e.to_string())),
        }
    }
}
impl<R: Read> BufRead for TempInputStream<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        match self {
            Self::Plain(reader) => reader.fill_buf(),
            Self::Snappy(reader) => reader.fill_buf(),
            Self::Failed(e) => Err(io::Error::other(e.to_string())),
        }
    }
    fn consume(&mut self, n: usize) {
        match self {
            Self::Plain(reader) => reader.consume(n),
            Self::Snappy(reader) => reader.consume(n),
            Self::Failed(_) => {}
        }
    }
}

pub enum TempOutputStream<W: Write> {
    Plain(BufWriter<W>),
    Snappy(SnappyOutputStream<BufWriter<W>>),
    Failed(SAMException),
}
impl<W: Write> TempOutputStream<W> {
    /// Let the pool compress a long stream. The destination gets the same bytes.
    pub(super) fn use_pool(&mut self) {
        if let Self::Snappy(writer) = self {
            writer.use_pool();
        }
    }
    /// See `SnappyOutputStream::fail_next`. A plain stream meets its failure again by itself.
    pub(super) fn fail_next(&mut self, error: io::Error) {
        if let Self::Snappy(writer) = self {
            writer.fail_next(error);
        }
    }
    /// See `SnappyOutputStream::leave_pool`.
    pub(super) fn leave_pool(&mut self) {
        if let Self::Snappy(writer) = self {
            writer.leave_pool();
        }
    }
    /// Report the failure of an earlier write that has not been noticed yet.
    pub(super) fn settle(&mut self) -> io::Result<()> {
        match self {
            Self::Snappy(writer) => writer.settle(),
            _ => Ok(()),
        }
    }
}
impl<W: Write> Write for TempOutputStream<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(writer) => writer.write(data),
            Self::Snappy(writer) => writer.write(data),
            Self::Failed(e) => Err(io::Error::other(e.to_string())),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(writer) => writer.flush(),
            Self::Snappy(writer) => writer.flush(),
            Self::Failed(e) => Err(io::Error::other(e.to_string())),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TempStreamFactory;

impl TempStreamFactory {
    pub fn new() -> Self {
        Self
    }

    /// Preserves the original infallible Rust entry point. Construction
    /// errors surface on read. Use tryWrapTempInputStream for eager errors.
    pub fn wrapTempInputStream<R: Read>(&self, input: R, buffer_size: i32) -> TempInputStream<R> {
        self.tryWrapTempInputStream(input, buffer_size)
            .unwrap_or_else(TempInputStream::Failed)
    }
    pub fn tryWrapTempInputStream<R: Read>(
        &self,
        input: R,
        buffer_size: i32,
    ) -> Result<TempInputStream<R>, SAMException> {
        let reader = BufReader::with_capacity(buffer_size.max(0) as usize, input);
        if !LOADER.isSnappyAvailable() {
            return Ok(TempInputStream::Plain(reader));
        }
        LOADER
            .wrapInputStream(reader)
            .map(TempInputStream::Snappy)
            .map_err(|e| SAMException::withMessageAndCause("Error creating SnappyInputStream", e))
    }

    /// The caller must flush to propagate delayed write errors.
    pub fn wrapTempOutputStream<W: Write>(
        &self,
        output: W,
        buffer_size: i32,
    ) -> TempOutputStream<W> {
        self.tryWrapTempOutputStream(output, buffer_size)
            .unwrap_or_else(TempOutputStream::Failed)
    }
    pub fn tryWrapTempOutputStream<W: Write>(
        &self,
        output: W,
        buffer_size: i32,
    ) -> Result<TempOutputStream<W>, SAMException> {
        let writer = BufWriter::with_capacity(buffer_size.max(0) as usize, output);
        if !LOADER.isSnappyAvailable() {
            return Ok(TempOutputStream::Plain(writer));
        }
        LOADER
            .wrapOutputStream(writer)
            .map(TempOutputStream::Snappy)
            .map_err(|e| SAMException::withMessageAndCause("Error creating SnappyOutputStream", e))
    }
}
