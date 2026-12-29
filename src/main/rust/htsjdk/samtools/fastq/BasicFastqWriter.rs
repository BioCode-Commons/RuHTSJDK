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
//! The Java writer uses PrintStream. It detects sink errors on a subsequent
//! checkError call in flush or close. Explicit native BGZF remains fallible.
#![allow(non_snake_case)]

use super::{FastqConstants, FastqEncoder, FastqRecord, FastqWriter};
use crate::htsjdk::samtools::util::{
    file_uri, BlockCompressedOutputStream, FileExtensions, IOUtil, Md5CalculatingOutputStream,
};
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

// PrintStream records a failed append and continues with the next field.
// FastqEncoder remains fallible when called on an ordinary Rust sink.
struct PrintSink<'a> {
    output: &'a mut dyn Write,
    failed: bool,
}
impl Write for PrintSink<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.failed |= self.output.write_all(bytes).is_err();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.failed |= self.output.flush().is_err();
        Ok(())
    }
}

pub struct BasicFastqWriter<W: Write> {
    trouble: bool,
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
        let normalized = IOUtil::java_file(path.as_ref());
        let path = normalized.as_path();
        let file = File::create(path).map_err(|error| {
            let mut uri = file_uri(path).unwrap_or_else(|_| path.display().to_string());
            if path.is_dir() && !uri.ends_with('/') {
                uri.push('/');
            }
            io::Error::new(
                error.kind(),
                format!("Error opening file for writing: {uri}"),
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
            path: Some(IOUtil::file_absolute_path(path)),
            trouble: false,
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
            trouble: false,
            close_action: None,
        }
    }

    fn write_error(&self) -> io::Error {
        let path = self.path.as_deref().unwrap_or_else(|| Path::new(""));
        io::Error::new(
            io::ErrorKind::BrokenPipe,
            format!("Error in writing fastq file {}", path.display()),
        )
    }

    fn sink(&mut self) -> Option<&mut dyn Write> {
        match self.writer.as_mut()? {
            Destination::Direct(writer) => Some(writer),
            Destination::Gzip(writer) => Some(writer.as_mut()),
            Destination::Md5(writer) => Some(writer.as_mut()),
            Destination::Md5Gzip(writer) => Some(writer.as_mut()),
        }
    }

    fn checkError(&mut self) -> io::Result<()> {
        // PrintStream.checkError flushes an open stream even if a previous
        // append has already failed. The error stays set once observed.
        if let Some(sink) = self.sink() {
            let failed = sink.flush().is_err();
            self.trouble |= failed;
        }
        if self.trouble {
            return Err(self.write_error());
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if self.close_action.is_some() {
            return match self.sink() {
                Some(out) => out.flush(),
                None => Err(self.write_error()),
            };
        }
        self.checkError()?;
        // The explicit flush follows checkError. Its own failure is observed
        // on the next check, including a flush after a successful close.
        let failed = self.sink().is_none_or(|out| out.flush().is_err());
        self.trouble |= failed;
        Ok(())
    }

    /// Append the platform line separator after the final quality string.
    pub fn write(&mut self, rec: &FastqRecord) -> io::Result<()> {
        let ending: &[u8] = if cfg!(windows) { b"\r\n" } else { b"\n" };
        let native = self.close_action.is_some();
        let Some(output) = self.sink() else {
            if native {
                return Err(self.write_error());
            }
            self.trouble = true;
            return Ok(());
        };
        if native {
            return FastqEncoder::write(output, rec)?.write_all(ending);
        }
        let mut stream = PrintSink {
            output,
            failed: false,
        };
        FastqEncoder::write(&mut stream, rec)?.write_all(ending)?;
        self.trouble |= stream.failed;
        Ok(())
    }

    pub fn close(&mut self) -> io::Result<()> {
        if let Some(close) = self.close_action {
            if self.writer.is_some() {
                self.flush()?;
                if let Some(Destination::Direct(mut writer)) = self.writer.take() {
                    close(&mut writer)?;
                }
            }
            return Ok(());
        }
        self.flush()?;
        // PrintStream.close first flushes its character encoder, then closes
        // the byte stream. A finalization error (including a failed MD5
        // sidecar) is recorded for the next check, not raised by close.
        if let Some(out) = self.sink() {
            let failed = out.flush().is_err();
            self.trouble |= failed;
        }
        let result = match self.writer.take() {
            Some(Destination::Gzip(mut writer)) => writer.get_mut().try_finish(),
            Some(Destination::Md5(mut writer)) => writer.get_mut().close(),
            Some(Destination::Md5Gzip(mut writer)) => writer.get_mut().close(),
            _ => Ok(()),
        };
        self.trouble |= result.is_err();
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
