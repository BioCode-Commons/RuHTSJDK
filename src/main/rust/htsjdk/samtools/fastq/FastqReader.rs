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
//! Four-line UTF-8 FASTQ reader with the Java reader's one-record lookahead.
//! The constructor parses the first record. Advancing parses the following record
//! before returning the buffered one, so errors surface at the same record boundary.
//! File constructors decode gzip members for .gz, .gzip and .bfq suffixes.
//! For explicit BGZF input, use fromBlockCompressed regardless of the filename.
#![allow(non_snake_case)]

use super::{FastqConstants, FastqRecord};
use crate::htsjdk::samtools::util::{
    decode_utf8, BgzfText, BlockCompressedInputStream, GzipInput, IOUtil,
};
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

enum Source<R: BufRead> {
    Plain(R),
    Bgzf(Box<BufReader<BgzfText<R>>>),
    Gzip(Box<BufReader<GzipInput<R>>>),
}

impl<R: BufRead> Source<R> {
    fn reader(&mut self) -> &mut dyn BufRead {
        match self {
            Self::Plain(input) => input,
            Self::Bgzf(input) => input.as_mut(),
            Self::Gzip(input) => input.as_mut(),
        }
    }
}

// A reader can fail while the UTF-8 decoder is waiting for more bytes.
// BufferedReader then discards its partial line, but the decoder retains
// the incomplete character. A valid prefix occupies at most three bytes.
fn incomplete_utf8(bytes: &[u8]) -> [u8; 3] {
    let suffix = &bytes[bytes.len().saturating_sub(3)..];
    let mut carry = [0; 3];
    if let Some(start) = suffix.iter().rposition(|&b| b & 0xc0 != 0x80) {
        let tail = &suffix[start..];
        // Java defers replacement of a surrogate until its third byte.
        if matches!(tail, [0xed, 0xa0..=0xbf])
            || std::str::from_utf8(tail).is_err_and(|err| err.error_len().is_none())
        {
            carry[..tail.len()].copy_from_slice(tail);
        }
    }
    carry
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadState {
    Ready,
    Failed,
    Stopped,
}

pub struct FastqReader<R: BufRead> {
    file: Option<PathBuf>,
    reader: Option<Source<R>>,
    close_action: Option<fn(&mut R) -> io::Result<()>>,
    nextRecord: Option<FastqRecord>,
    line: i32,
    skipBlankLines: bool,
    skipLF: bool,
    state: ReadState,
    incomplete: [u8; 3],
}

impl FastqReader<BufReader<File>> {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::openWithOptions(path, false)
    }

    pub fn openWithOptions(path: impl AsRef<Path>, skipBlankLines: bool) -> io::Result<Self> {
        let normalized = IOUtil::java_file(path.as_ref());
        let path = normalized.as_path();
        let opening =
            |kind| io::Error::new(kind, format!("Error opening file: {}", path.display()));
        let file = File::open(path).map_err(|e| opening(e.kind()))?;
        let reader = BufReader::with_capacity(128 * 1024, file);
        let source = if FastqConstants::hasGzipFileExtension(path) {
            let decoder = GzipInput::new(reader).map_err(|e| opening(e.kind()))?;
            Source::Gzip(Box::new(BufReader::with_capacity(128 * 1024, decoder)))
        } else {
            Source::Plain(reader)
        };
        Self::withSource(Some(normalized), source, skipBlankLines)
    }
}

impl<'a> FastqReader<BufReader<BlockCompressedInputStream<'a>>> {
    /// Wrap a BGZF stream after the caller has selected or positioned it.
    pub fn fromBlockCompressed(
        file: Option<&Path>,
        input: BlockCompressedInputStream<'a>,
        skipBlankLines: bool,
    ) -> io::Result<Self> {
        let source = Source::Bgzf(Box::new(BufReader::new(BgzfText::fastq(input))));
        let mut reader = Self::withSource(file.map(IOUtil::java_file), source, skipBlankLines)?;
        reader.close_action = Some(|buffer| buffer.get_mut().close());
        Ok(reader)
    }
}

// Character.isWhitespace excludes nonbreaking spaces and includes four ASCII separators.
fn isBlank(text: &str) -> bool {
    text.chars().all(|c| match c {
        '\u{001c}'..='\u{001f}' => true,
        '\u{0085}' | '\u{00a0}' | '\u{2007}' | '\u{202f}' => false,
        _ => c.is_whitespace(),
    })
}

impl<R: BufRead> FastqReader<R> {
    pub fn new(reader: R) -> io::Result<Self> {
        Self::withReader(None, reader, false)
    }

    /// An optional file label supplies the original path for diagnostics.
    pub fn withReader(file: Option<&Path>, reader: R, skipBlankLines: bool) -> io::Result<Self> {
        Self::withSource(
            file.map(IOUtil::java_file),
            Source::Plain(reader),
            skipBlankLines,
        )
    }

    fn withSource(
        file: Option<PathBuf>,
        reader: Source<R>,
        skipBlankLines: bool,
    ) -> io::Result<Self> {
        let mut this = Self {
            file,
            reader: Some(reader),
            close_action: None,
            nextRecord: None,
            line: 1,
            skipBlankLines,
            skipLF: false,
            state: ReadState::Ready,
            incomplete: [0; 3],
        };
        this.nextRecord = this.readNextRecord()?;
        Ok(this)
    }

    fn error(&self, kind: io::ErrorKind, msg: impl fmt::Display) -> io::Error {
        let path = self
            .file
            .as_deref()
            .map(IOUtil::file_absolute_path)
            .unwrap_or_default();
        io::Error::new(
            kind,
            format!("{msg} at line {} in fastq {}", self.line, path.display()),
        )
    }

    // BufferedReader.readLine handles CR, LF and CRLF, even across buffer boundaries.
    fn readLine(&mut self) -> io::Result<Option<String>> {
        let Some(source) = self.reader.as_mut() else {
            self.state = ReadState::Stopped;
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"));
        };
        let reader = source.reader();
        let mut bytes = Vec::new();
        if self.incomplete[0] != 0 {
            bytes.extend(self.incomplete.into_iter().take_while(|&b| b != 0));
            self.incomplete = [0; 3];
        }
        loop {
            let buf = match reader.fill_buf() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.incomplete = incomplete_utf8(&bytes);
                    self.state = if self.state == ReadState::Ready {
                        ReadState::Failed
                    } else {
                        ReadState::Stopped
                    };
                    return Err(e);
                }
                Ok(buf) => buf,
            };
            self.state = ReadState::Ready;
            if buf.is_empty() {
                if bytes.is_empty() {
                    return Ok(None);
                }
                break;
            }
            if self.skipLF {
                self.skipLF = false;
                if buf[0] == b'\n' {
                    reader.consume(1);
                    continue;
                }
            }
            if let Some(end) = memchr::memchr2(b'\n', b'\r', buf) {
                self.skipLF = buf[end] == b'\r';
                // A complete line usually fits in one buffer. Allocate the
                // exact size directly and retain the split-line fallback.
                if bytes.is_empty() {
                    bytes = buf[..end].to_vec();
                } else {
                    bytes.extend_from_slice(&buf[..end]);
                }
                reader.consume(end + 1);
                break;
            }
            let n = buf.len();
            bytes.extend_from_slice(buf);
            reader.consume(n);
        }
        // InputStreamReader replaces malformed input in the default UTF-8 profile.
        // The common case retains the original allocation.
        Ok(Some(decode_utf8(bytes)))
    }

    fn readLineConditionallySkippingBlanks(&mut self) -> io::Result<Option<String>> {
        loop {
            match self.readLine() {
                Ok(Some(line)) if self.skipBlankLines && isBlank(&line) => continue,
                Err(e) => return Err(self.error(e.kind(), e)),
                result => return result,
            }
        }
    }

    fn requiredLine(&mut self, kind: &str) -> io::Result<String> {
        match self.readLineConditionallySkippingBlanks()? {
            None => Err(self.error(
                io::ErrorKind::UnexpectedEof,
                format_args!("File is too short - missing {kind}"),
            )),
            Some(s) if isBlank(&s) => {
                Err(self.error(io::ErrorKind::InvalidData, format_args!("Missing {kind}")))
            }
            Some(s) => Ok(s),
        }
    }

    fn readNextRecord(&mut self) -> io::Result<Option<FastqRecord>> {
        let Some(mut name) = self.readLineConditionallySkippingBlanks()? else {
            return Ok(None);
        };
        if isBlank(&name) {
            return Err(self.error(io::ErrorKind::InvalidData, "Missing sequence header"));
        }
        if !name.starts_with(FastqConstants::SEQUENCE_HEADER) {
            return Err(self.error(
                io::ErrorKind::InvalidData,
                format_args!("Sequence header must start with @: {name}"),
            ));
        }
        let bases = self.requiredLine("Sequence Line")?;
        let mut header = self.requiredLine("Quality Header")?;
        if !header.starts_with(FastqConstants::QUALITY_HEADER) {
            return Err(self.error(
                io::ErrorKind::InvalidData,
                format_args!("Quality header must start with +: {header}"),
            ));
        }
        let qualities = self.requiredLine("Quality Line")?;
        if FastqRecord::stringLength(&bases) != FastqRecord::stringLength(&qualities) {
            return Err(self.error(
                io::ErrorKind::InvalidData,
                "Sequence and quality line must be the same length",
            ));
        }
        name.remove(0);
        header.remove(0);
        self.line = self.line.wrapping_add(4);
        Ok(Some(FastqRecord::fromStrings(
            Some(name),
            Some(bases),
            Some(header),
            Some(qualities),
        )))
    }

    pub fn hasNext(&self) -> bool {
        self.nextRecord.is_some()
    }

    /// Java-style exhaustion error. Iterator::next uses Rust's None instead.
    pub fn nextRecord(&mut self) -> io::Result<FastqRecord> {
        if !self.hasNext() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "next() called when !hasNext()",
            ));
        }
        let next = self.readNextRecord()?;
        Ok(std::mem::replace(&mut self.nextRecord, next).unwrap())
    }

    pub fn iterator(&mut self) -> &mut Self {
        // An explicit Java-style restart retries the current lookahead.
        self.state = ReadState::Ready;
        self
    }

    pub fn remove(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Unsupported operation",
        ))
    }

    /// Logical start of the next record to read, including lookahead. Skipped blanks do not count.
    pub fn getLineNumber(&self) -> i32 {
        self.line
    }

    pub fn getFile(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Release the input handle. Buffered records still follow the lookahead contract.
    pub fn close(&mut self) {
        let _ = self.tryClose();
    }

    /// Check for errors from an explicit BGZF input's close operation.
    pub fn tryClose(&mut self) -> io::Result<()> {
        if let (Some(close), Some(Source::Bgzf(reader))) = (self.close_action, self.reader.take()) {
            let mut inner = reader.into_inner().into_inner();
            close(&mut inner).map_err(|e| self.error(e.kind(), e))?;
        }
        Ok(())
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl<R: BufRead> Iterator for FastqReader<R> {
    type Item = io::Result<FastqRecord>;

    /// Retry after a malformed line or a transient read error. Once a
    /// closed reader or repeated I/O failure makes no progress, stop the
    /// Rust iterator. Explicit nextRecord calls can always retry.
    fn next(&mut self) -> Option<Self::Item> {
        if self.state == ReadState::Stopped || !self.hasNext() {
            return None;
        }
        Some(self.nextRecord())
    }
}

impl<R: BufRead> fmt::Display for FastqReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let file = self.getFile().unwrap_or_else(|| Path::new(""));
        write!(f, "FastqReader[{} Line:{}]", file.display(), self.line)
    }
}
