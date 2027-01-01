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

impl<R: io::Read> FastqReader<BufReader<R>> {
    /// Like nextRecord, with an optional previously consumed record for storage.
    /// Inspect only bytes already buffered. Leave split lines, CR line endings,
    /// blank lines, malformed records and decoding to the normal reader.
    pub fn nextRecordReusing(
        &mut self,
        reuse: Option<FastqRecord>,
    ) -> io::Result<FastqRecord> {
        if !self.hasNext() || self.skipLF || self.incomplete[0] != 0 || self.state != ReadState::Ready {
            return self.nextRecord();
        }
        let Some(Source::Plain(r)) = self.reader.as_mut() else {
            return self.nextRecord();
        };
        let Some(mut next) = reuse else {
            return self.nextRecord();
        };
        let Some(consumed) = Self::bufferedRecord(r.buffer(), &mut next) else {
            return self.nextRecord();
        };
        r.consume(consumed);
        self.line = self.line.wrapping_add(4);
        Ok(self.nextRecord.replace(next).unwrap())
    }

    fn bufferedRecord(buf: &[u8], into: &mut FastqRecord) -> Option<usize> {
        let (consumed, [name, bases, header, qualities]) = Self::bufferedLines(buf, None)?;
        into.replaceLines(name, bases, header, qualities);
        Some(consumed)
    }

    // Validate an existing window once, without filling the reader. The
    // normal record path still owns split characters and malformed data.
    fn asciiWindow(buf: &[u8]) -> Option<&str> {
        buf.is_ascii().then(|| std::str::from_utf8(buf).ok()).flatten()
    }

    fn bufferedLines<'a>(buf: &'a [u8], window: Option<&'a str>) -> Option<(usize, [&'a str; 4])> {
        fn line(input: &mut &[u8]) -> Option<usize> {
            let n = memchr::memchr2(b'\n', b'\r', input)?;
            if input[n] != b'\n' {
                return None;
            }
            *input = &input[n + 1..];
            Some(n)
        }
        let mut rest = buf;
        let name_size = line(&mut rest)?;
        let base_at = buf.len() - rest.len();
        let base_size = line(&mut rest)?;
        let header_at = buf.len() - rest.len();
        let header_size = if rest.starts_with(b"+\n") {
            rest = &rest[2..];
            1
        } else {
            line(&mut rest)?
        };
        let quality_at = buf.len() - rest.len();
        let quality_size = line(&mut rest)?;
        let consumed = buf.len() - rest.len();
        if name_size == 0 || buf[0] != b'@' || header_size == 0 || buf[header_at] != b'+'
            || base_size != quality_size
        {
            return None;
        }
        // ASCII has the same number of bytes and Java UTF-16 code units.
        let text = match window {
            Some(s) => &s[..consumed],
            None => Self::asciiWindow(&buf[..consumed])?,
        };
        let name = &text[1..name_size];
        let bases = &text[base_at..base_at + base_size];
        let header = &text[header_at + 1..header_at + header_size];
        let qualities = &text[quality_at..quality_at + quality_size];
        if isBlank(bases) || isBlank(qualities) {
            return None;
        }
        Some((consumed, [name, bases, header, qualities]))
    }

    /// Visit complete single reads without copying each record into Strings.
    /// A complete lookahead is required because nextRecord reads it before
    /// returning the current read. Declining a read leaves it unconsumed.
    pub fn visitBufferedReads<E>(
        &mut self,
        mut visit: impl FnMut(&str, &str, &str) -> Result<bool, E>,
    ) -> Result<i32, E> {
        if self.state != ReadState::Ready || self.skipLF || self.incomplete[0] != 0 {
            return Ok(0);
        }
        let (Some(Source::Plain(reader)), Some(first)) =
            (&mut self.reader, &mut self.nextRecord) else { return Ok(0) };
        let (Some(name), Some(bases), Some(qualities)) =
            (first.getReadName(), first.getReadString(), first.getBaseQualityString())
            else { return Ok(0) };
        let mut current = (name, bases, qualities);
        let mut count = 0_i32;
        let mut offset = 0;
        let mut pending = None;
        let mut failure = None;
        let data = reader.buffer();
        let mut window = None;
        loop {
            // Avoid rescanning large buffers when the consumer declines
            // a record or returns early for a non-standard encoding.
            if count == 4 { window = Self::asciiWindow(data); }
            let Some((size, next)) = Self::bufferedLines(&data[offset..], window.map(|s| &s[offset..]))
                else { break };
            match visit(current.0, current.1, current.2) {
                Ok(false) => break,
                Ok(true) => {}
                Err(e) => failure = Some(e),
            }
            offset += size;
            count = count.wrapping_add(1);
            pending = Some(next);
            if failure.is_some() { break; }
            current = (next[0], next[1], next[3]);
        }
        if let Some([name, bases, header, qualities]) = pending {
            first.replaceLines(name, bases, header, qualities);
            reader.consume(offset);
            self.line = self.line.wrapping_add(count.wrapping_mul(4));
        }
        failure.map_or(Ok(count), Err)
    }

    /// Visit pairs that already have a complete lookahead on both sides.
    /// The two triples contain the name, bases and qualities. Ok(false) leaves
    /// the current pair for the ordinary reader. A writer error consumes it.
    pub fn visitBufferedPairs<E>(
        left: &mut Self,
        right: &mut Self,
        mut visit: impl FnMut([&str; 3], [&str; 3]) -> Result<bool, E>,
    ) -> Result<i32, E> {
        fn current(record: &FastqRecord) -> [&str; 3] {
            [record.getReadName().unwrap_or_default(),
             record.getReadString().unwrap_or_default(),
             record.getBaseQualityString().unwrap_or_default()]
        }
        let ready = |r: &Self| r.state == ReadState::Ready && !r.skipLF && r.incomplete[0] == 0;
        if !ready(left) || !ready(right) {
            return Ok(0);
        }
        let (Some(Source::Plain(a)), Some(Source::Plain(b))) =
            (&mut left.reader, &mut right.reader) else { return Ok(0) };
        let (Some(first), Some(second)) = (&mut left.nextRecord, &mut right.nextRecord)
            else { return Ok(0) };
        let (mut l, mut r) = (current(first), current(second));
        let (mut i, mut j, mut count) = (0, 0, 0_i32);
        let mut pending = None;
        let mut failure = None;
        // Inspect only the existing buffers. Stop before a refill, a split
        // line, or a validation error so nextRecord keeps its error ordering.
        let (left_data, right_data) = (a.buffer(), b.buffer());
        let (mut aw, mut bw) = (None, None);
        loop {
            if count == 4 {
                aw = Self::asciiWindow(left_data);
                bw = Self::asciiWindow(right_data);
            }
            let Some((n, x)) = Self::bufferedLines(&left_data[i..], aw.map(|s| &s[i..]))
                else { break };
            let Some((m, y)) = Self::bufferedLines(&right_data[j..], bw.map(|s| &s[j..]))
                else { break };
            match visit(l, r) {
                Ok(false) => break,
                Ok(true) => {}
                Err(e) => failure = Some(e),
            }
            i += n;
            j += m;
            count = count.wrapping_add(1);
            pending = Some((x, y));
            if failure.is_some() { break; }
            l = [x[0], x[1], x[3]];
            r = [y[0], y[1], y[3]];
        }
        if let Some((x, y)) = pending {
            first.replaceLines(x[0], x[1], x[2], x[3]);
            second.replaceLines(y[0], y[1], y[2], y[3]);
            a.consume(i);
            b.consume(j);
            left.line = left.line.wrapping_add(count.wrapping_mul(4));
            right.line = right.line.wrapping_add(count.wrapping_mul(4));
        }
        match failure {
            Some(e) => Err(e),
            None => Ok(count),
        }
    }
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
