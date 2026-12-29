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
//! Synchronous FASTQ output. The file constructors select gzip by filename.
//! The optional .md5 sidecar describes the UTF-8 FASTQ bytes before compression.
//! Rust I/O failures propagate immediately through the fallible writer methods.
#![allow(non_snake_case)]

use super::{FastqConstants, FastqEncoder, FastqRecord, FastqWriter};
use crate::htsjdk::samtools::util::{
    file_uri, BlockCompressedOutputStream, FileExtensions, IOUtil, Md5CalculatingOutputStream,
};
use crate::htsjdk::samtools::SAMException;
use flate2::{write::GzEncoder, Compression};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

const BUFFER_SIZE: usize = 128 * 1024;
type HashedFile<W> = Box<BufWriter<Md5CalculatingOutputStream<W>>>;

enum Destination<W: Write> {
    Direct(W),
    Gzip(Box<BufWriter<GzEncoder<File>>>),
    Md5(HashedFile<File>),
    Md5Gzip(HashedFile<GzEncoder<File>>),
}

pub struct BasicFastqWriter<W: Write> {
    writer: Option<Destination<W>>,
    path: Option<PathBuf>,
    close_action: Option<fn(&mut W) -> io::Result<()>>,
}

impl BasicFastqWriter<BufWriter<File>> {
    /// Create or truncate a FASTQ file. A .gz, .gzip or .bfq suffix selects gzip.
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::createWithMd5(path, false)
    }

    /// Java File constructor with the createMd5 option. Close the writer
    /// explicitly to finish compression and write the digest without a newline.
    pub fn createWithMd5(path: impl AsRef<Path>, createMd5: bool) -> io::Result<Self> {
        let path = path.as_ref();
        let file = File::create(path).map_err(|error| {
            let mut uri = file_uri(path).unwrap_or_else(|_| path.display().to_string());
            if path.is_dir() && !uri.ends_with('/') {
                uri.push('/');
            }
            let message = format!("Error opening file for writing: {uri}");
            let error = IOUtil::unopened(path)(error);
            io::Error::new(
                error.kind(),
                SAMException::withMessageAndCause(message, error),
            )
        })?;
        let gzip = FastqConstants::hasGzipFileExtension(path);
        let writer = if createMd5 {
            let mut digest = path.as_os_str().to_os_string();
            digest.push(FileExtensions::MD5);
            let sidecar = Some(Path::new(&digest));
            if gzip {
                // The encoder must finish its trailer before the MD5 sidecar
                // is committed. The checksum covers the input to the encoder.
                let encoder = GzEncoder::new(file, Compression::new(5));
                let hash = Md5CalculatingOutputStream::withCloseAction(
                    encoder,
                    sidecar,
                    GzEncoder::try_finish,
                );
                Destination::Md5Gzip(Box::new(BufWriter::with_capacity(BUFFER_SIZE, hash)))
            } else {
                let hash = Md5CalculatingOutputStream::new(file, sidecar);
                Destination::Md5(Box::new(BufWriter::with_capacity(BUFFER_SIZE, hash)))
            }
        } else if gzip {
            let encoder = GzEncoder::new(file, Compression::new(5));
            Destination::Gzip(Box::new(BufWriter::with_capacity(BUFFER_SIZE, encoder)))
        } else {
            Destination::Direct(BufWriter::with_capacity(BUFFER_SIZE, file))
        };
        Ok(Self {
            writer: Some(writer),
            path: Some(
                std::env::current_dir()
                    .map(|cwd| cwd.join(path))
                    .unwrap_or_else(|_| path.to_owned()),
            ),
            close_action: None,
        })
    }
}

impl<'a> BasicFastqWriter<BlockCompressedOutputStream<'a>> {
    /// Explicit BGZF output. This also closes the block writer to emit its
    /// terminator and any attached index.
    pub fn fromBlockCompressed(stream: BlockCompressedOutputStream<'a>) -> Self {
        Self {
            close_action: Some(BlockCompressedOutputStream::close),
            ..Self::new(stream)
        }
    }
}

impl<W: Write> BasicFastqWriter<W> {
    /// Use a caller-supplied writer without inspecting the output filename.
    pub fn new(writer: W) -> Self {
        Self {
            writer: Some(Destination::Direct(writer)),
            path: None,
            close_action: None,
        }
    }

    fn sink(&mut self) -> io::Result<&mut dyn Write> {
        match self.writer.as_mut() {
            Some(Destination::Direct(writer)) => Ok(writer),
            Some(Destination::Gzip(writer)) => Ok(writer.as_mut()),
            Some(Destination::Md5(writer)) => Ok(writer.as_mut()),
            Some(Destination::Md5Gzip(writer)) => Ok(writer.as_mut()),
            None => {
                let path = self.path.as_deref().unwrap_or_else(|| Path::new(""));
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    format!("Error in writing fastq file {}", path.display()),
                ))
            }
        }
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.sink()?.flush()
    }

    /// Append the platform line separator after the final quality string.
    pub fn write(&mut self, rec: &FastqRecord) -> io::Result<()> {
        let out = FastqEncoder::write(self.sink()?, rec)?;
        out.write_all(if cfg!(windows) { b"\r\n" } else { b"\n" })
    }

    pub fn close(&mut self) -> io::Result<()> {
        if self.writer.is_none() {
            return Ok(());
        }
        self.flush()?;
        match self.writer.take() {
            Some(Destination::Direct(mut writer)) => {
                if let Some(close) = self.close_action {
                    close(&mut writer)?;
                }
            }
            Some(Destination::Gzip(mut writer)) => writer.get_mut().try_finish()?,
            Some(Destination::Md5(mut writer)) => writer.get_mut().close()?,
            Some(Destination::Md5Gzip(mut writer)) => writer.get_mut().close()?,
            None => {}
        }
        Ok(())
    }
}

impl<W: Write> FastqWriter for BasicFastqWriter<W> {
    fn write(&mut self, rec: &FastqRecord) -> io::Result<()> {
        Self::write(self, rec)
    }

    fn close(&mut self) -> io::Result<()> {
        Self::close(self)
    }
}
