/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Indexed access to BGZF text through a Tabix index. Queries take zero-based
//! half-open ranges. The region-string overload parses one-based coordinates.
//! A query borrows the reader's single compressed cursor until it is dropped.
#![allow(non_snake_case)]

use crate::htsjdk::{
    samtools::{
        cram::io::CramInput,
        seekablestream::{SeekableBufferedStream, SeekableFileStream, SeekableStream},
        util::{
            decode_utf8, heap_limit, input_warnings, BlockCompressedInputStream, FileExtensions,
            FormatUtil,
        },
        GenomicIndexUtil, SAMException,
    },
    tribble::{
        index::tabix::TabixFormat,
        util::{local_path, ParsingUtils, TIntv, TPair64, TabixUtils},
    },
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt,
    fs::File,
    io::{self, Read},
};

#[derive(Default)]
struct ReferenceIndex {
    bins: HashMap<i32, Vec<TPair64>>,
    linear: Vec<i64>,
    /// How many entries `linear` should have. Those that the index lacks are 0.
    linear_length: usize,
}

struct Index {
    format: TabixFormat,
    names: HashMap<String, i32>,
    sequences: Vec<ReferenceIndex>,
}

pub struct TabixReader<'a> {
    file_path: String,
    input: BlockCompressedInputStream<'a>,
    index: Index,
    /// The name of an index that ends too early, until a query has warned of it.
    cut_index: Option<String>,
}

fn substring_error(begin: usize, end: i32, length: usize) -> io::Error {
    unchecked(
        "java.lang.StringIndexOutOfBoundsException",
        format!("begin {begin}, end {end}, length {length}"),
    )
}

fn unchecked(class: &'static str, message: impl Into<String>) -> io::Error {
    io::Error::other(SAMException::withClassName(class, message.into()))
}

fn number(s: &str) -> io::Result<i32> {
    FormatUtil::new()
        .parseInt(s)
        .map_err(|message| unchecked("java.lang.NumberFormatException", message))
}

fn open(path: &str) -> io::Result<SeekableFileStream> {
    let resolved = local_path(path)?;
    SeekableFileStream::new(&resolved).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                err.kind(),
                format!("{} (No such file or directory)", resolved.display()),
            )
        } else {
            err
        }
    })
}

impl<'a> TabixReader<'a> {
    /// Open a local file or file URI. The default index ends in .tbi.
    pub fn new(file_path: &str) -> io::Result<Self> {
        Self::withIndex(file_path, None)
    }

    pub fn withIndex(file_path: &str, index_path: Option<&str>) -> io::Result<Self> {
        Self::fromSeekable(
            file_path,
            index_path,
            SeekableBufferedStream::new(open(file_path)?),
        )
    }

    /// HTSJDK skips the channel wrappers for local files. For custom sources
    /// supply native seekable streams directly with fromStreams.
    pub fn withWrappers(
        file_path: &str,
        index_path: Option<&str>,
        _wrapper: Option<fn(File) -> File>,
        _index_wrapper: Option<fn(File) -> File>,
    ) -> io::Result<Self> {
        Self::withIndex(file_path, index_path)
    }

    pub fn fromSeekable(
        file_path: &str,
        index_path: Option<&str>,
        stream: impl SeekableStream + 'a,
    ) -> io::Result<Self> {
        let default_index;
        let path = if let Some(path) = index_path {
            path
        } else {
            default_index = ParsingUtils::appendToPath(file_path, FileExtensions::TABIX_INDEX);
            &default_index
        };
        let index = SeekableBufferedStream::withBufferSize(open(path)?, 128000)?;
        Self::fromNamedStreams(file_path, stream, path, index)
    }

    pub fn fromSeekableWithWrapper(
        file_path: &str,
        index_path: Option<&str>,
        stream: impl SeekableStream + 'a,
        _index_wrapper: Option<fn(File) -> File>,
    ) -> io::Result<Self> {
        Self::fromSeekable(file_path, index_path, stream)
    }

    /// The data stream remains open through the reader's lifetime. The
    /// independent index stream is consumed and closed during construction.
    pub fn fromStreams(
        file_path: &str,
        stream: impl SeekableStream + 'a,
        index_stream: impl SeekableStream,
    ) -> io::Result<Self> {
        let index_path = ParsingUtils::appendToPath(file_path, FileExtensions::TABIX_INDEX);
        Self::fromNamedStreams(file_path, stream, &index_path, index_stream)
    }

    /// `index_path` is for the warning about an index that ends too early.
    pub fn fromNamedStreams(
        file_path: &str,
        stream: impl SeekableStream + 'a,
        index_path: &str,
        index_stream: impl SeekableStream,
    ) -> io::Result<Self> {
        let input = BlockCompressedInputStream::fromSeekable(stream).forLines();
        let mut raw = BlockCompressedInputStream::fromSeekable(index_stream);
        let (index, cut) = Index::read(&mut raw)?;
        raw.close()?;
        Ok(Self {
            file_path: file_path.to_owned(),
            input,
            index,
            cut_index: cut.then(|| index_path.to_owned()),
        })
    }

    pub fn getSource(&self) -> &str {
        &self.file_path
    }

    /// One bulk read, with zero padding on a short return or EOF.
    pub fn readInt(input: &mut (impl CramInput + ?Sized)) -> io::Result<i32> {
        let mut bytes = [0; 4];
        input.read_bytes(&mut bytes)?;
        Ok(i32::from_le_bytes(bytes))
    }

    pub fn readLong(input: &mut (impl CramInput + ?Sized)) -> io::Result<i64> {
        let mut bytes = [0; 8];
        input.read_bytes(&mut bytes)?;
        Ok(i64::from_le_bytes(bytes))
    }

    /// Static readLine(InputStream) overload. Each unsigned byte maps to
    /// one character. Only LF terminates a line, so CR is preserved. A
    /// final line without LF is discarded even if some bytes were read.
    pub fn readLineFrom(input: &mut (impl CramInput + ?Sized)) -> io::Result<Option<String>> {
        let mut line = String::with_capacity(1000);
        loop {
            match input.read_byte()? {
                n if n < 0 => return Ok(None),
                10 => return Ok(Some(line)),
                n => line.push(char::from(n as u8)),
            }
        }
    }

    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        Self::readLineFrom(&mut self.input)
    }

    pub fn chr2tid(&self, chr: &str) -> i32 {
        self.index.chr2tid(chr)
    }

    pub fn getChromosomes(&self) -> HashSet<&str> {
        self.index.names.keys().map(String::as_str).collect()
    }

    /// Preserve the first-colon and first-hyphen split used by HTSJDK.
    pub fn parseReg(&self, region: &str) -> io::Result<[i32; 3]> {
        let colon = region.find(':');
        let hyphen = region.find('-');
        let name = &region[..colon.unwrap_or(region.len())];
        let beg = if let Some(pos) = colon {
            let end = hyphen.unwrap_or(region.len());
            let start = pos + 1;
            let s = region.get(start..end).ok_or_else(|| {
                substring_error(
                    region[..start].encode_utf16().count(),
                    region[..end].encode_utf16().count() as i32,
                    region.encode_utf16().count(),
                )
            })?;
            number(s)?.wrapping_sub(1)
        } else {
            0
        };
        let end = if let Some(pos) = hyphen {
            number(&region[pos + 1..])?
        } else {
            i32::MAX
        };
        Ok([self.chr2tid(name), beg, end])
    }

    /// Numeric query. Unknown references and empty ranges return an exhausted iterator.
    pub fn query(&mut self, tid: i32, beg: i32, end: i32) -> TabixIterator<'_, 'a> {
        if let Some(index) = self.cut_index.take() {
            // HTSJDK says nothing, and a query finds no record of the contigs that are missing.
            input_warnings::warn(
                &index,
                "ends before its last entry. It is probably truncated, and records can be missing.",
            );
        }
        let chunks = self
            .index
            .sequences
            .get(tid as usize)
            .map_or_else(Vec::new, |r| r.query(beg, end));
        TabixIterator {
            input: &mut self.input,
            index: &self.index,
            target: TIntv { tid, beg, end },
            standard_vcf: self.index.format == TabixFormat::VCF,
            target_name: None,
            chunks,
            next_chunk: 0,
            current: 0,
            eof: false,
            failed: false,
        }
    }

    pub fn queryRegion(&mut self, region: &str) -> io::Result<TabixIterator<'_, 'a>> {
        let [tid, beg, end] = self.parseReg(region)?;
        Ok(self.query(tid, beg, end))
    }

    pub fn queryChromosome(&mut self, chr: &str, start: i32, end: i32) -> TabixIterator<'_, 'a> {
        self.query(self.chr2tid(chr), start, end)
    }

    pub fn close(&mut self) {
        let _ = self.input.close();
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for TabixReader<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TabixReader: filename:{}", self.file_path)
    }
}

/// The fields of an index. HTSJDK reads zeros behind its end, and goes on.
pub(crate) struct TabixFields<'i, 'a> {
    input: &'i mut BlockCompressedInputStream<'a>,
    /// The last field was not complete.
    pub(crate) ended: bool,
}

impl<'i, 'a> TabixFields<'i, 'a> {
    pub(crate) fn new(input: &'i mut BlockCompressedInputStream<'a>) -> Self {
        Self {
            input,
            ended: false,
        }
    }

    fn bytes<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.ended |= self.input.readBuffer(&mut bytes)? < N as i32;
        Ok(bytes)
    }

    pub(crate) fn int(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.bytes()?))
    }

    fn long(&mut self) -> io::Result<i64> {
        Ok(i64::from_le_bytes(self.bytes()?))
    }

    /// The length of an array with elements of `size` bytes.
    fn length(&mut self, size: usize) -> io::Result<usize> {
        let n = self.int()?;
        let length = usize::try_from(n)
            .map_err(|_| unchecked("java.lang.NegativeArraySizeException", n.to_string()))?;
        heap_limit::check(length)?;
        heap_limit::check(length.saturating_mul(size).min(i32::MAX as usize - 2))?;
        Ok(length)
    }

    /// The names of the contigs, with their lengths in bytes. Bytes that are missing are zeros,
    /// and each zero ends a name. The number is that of the empty names at the end.
    pub(crate) fn names(&mut self) -> io::Result<(Vec<(String, i32)>, usize)> {
        let length = self.length(1)?;
        // Grow only for bytes actually present in the compressed input.
        let mut bytes = Vec::new();
        (&mut *self.input)
            .take(length as u64)
            .read_to_end(&mut bytes)?;
        let missing = length - bytes.len();
        self.ended |= missing > 0;
        if missing > 0 {
            bytes.push(0);
        }
        let names = bytes
            .split_inclusive(|&b| b == 0)
            .filter_map(|field| field.strip_suffix(&[0]))
            .map(|name| (decode_utf8(name.to_vec()), name.len() as i32))
            .collect();
        Ok((names, missing.saturating_sub(1)))
    }
}

impl Index {
    fn read(input: &mut BlockCompressedInputStream<'_>) -> io::Result<(Self, bool)> {
        let mut input = TabixFields::new(input);
        input.int()?;
        let references = input.length(4)?;
        let format = TabixFormat::withColumns(
            input.int()?,
            input.int()?,
            input.int()?,
            input.int()?,
            input.int()? as u16,
            input.int()?,
        );
        let (list, empty) = input.names()?;
        let count = list.len() + empty;
        if count > references {
            return Err(unchecked(
                "java.lang.ArrayIndexOutOfBoundsException",
                format!("Index {references} out of bounds for length {references}"),
            ));
        }
        let mut names = HashMap::new();
        for (i, (name, _)) in list.into_iter().enumerate() {
            names.insert(name, i as i32);
        }
        if empty > 0 {
            names.insert(String::new(), count as i32 - 1);
        }
        // Contigs behind the end of the index have no entries.
        let mut sequences = Vec::new();
        for _ in 0..references {
            if input.ended {
                break;
            }
            sequences.push(ReferenceIndex::read(&mut input)?);
        }
        let index = Self {
            format,
            names,
            sequences,
        };
        Ok((index, input.ended))
    }

    fn chr2tid(&self, chr: &str) -> i32 {
        self.names.get(chr).copied().unwrap_or(-1)
    }

    /// Standard VCF only. The single END value overrides the one-base REF
    /// length. Parse both coordinates on every row. Any other shape or parse
    /// failure goes through interval(), including its original diagnostics.
    fn reference_block<'r>(
        &'r self,
        line: &str,
        tid: i32,
        target_name: &mut Option<&'r str>,
    ) -> Option<TIntv> {
        let rest = if let Some(name) = *target_name {
            line.strip_prefix(name)?.strip_prefix('\t')?
        } else {
            let (chrom, rest) = line.split_once('\t')?;
            let (name, &actual_tid) = self.names.get_key_value(chrom)?;
            if actual_tid != tid {
                return None;
            }
            // The index is immutable throughout the query. Keep its key,
            // never a reference to a line in a reusable BGZF buffer.
            *target_name = Some(name.as_str());
            rest
        };
        let (pos, rest) = rest.split_once('\t')?;
        let rest = rest.strip_prefix(".\t")?;
        if !matches!(
            rest.as_bytes().first(),
            Some(b'A' | b'C' | b'G' | b'T' | b'N')
        ) {
            return None;
        }
        let rest = rest[1..].strip_prefix("\t<NON_REF>\t.\t")?;
        let info = rest
            .strip_prefix(".\tEND=")
            .or_else(|| rest.strip_prefix("PASS\tEND="))?;
        let (end, _) = info.split_once('\t')?;
        Some(TIntv {
            tid,
            beg: pos.parse::<i32>().ok()?.wrapping_sub(1).max(0),
            end: end.parse().ok()?,
        })
    }

    fn interval(&self, record: &str) -> io::Result<TIntv> {
        let mut interval = TIntv::new();
        let format = &self.format;
        let mut fields = record.split('\t').enumerate().peekable();
        while let Some((i, field)) = fields.next() {
            let column = i as i32 + 1;
            if column == format.sequenceColumn {
                interval.tid = self.chr2tid(field);
            } else if column == format.startPositionColumn {
                let position = number(field)?;
                if format.flags & TabixFormat::ZERO_BASED != 0 {
                    interval.beg = position.max(0);
                    interval.end = position.wrapping_add(1).max(1);
                } else {
                    interval.beg = position.wrapping_sub(1).max(0);
                    interval.end = position.max(1);
                }
            } else {
                match format.flags & 0xffff {
                    TabixFormat::GENERIC_FLAGS if column == format.endPositionColumn => {
                        interval.end = number(field)?;
                    }
                    TabixFormat::SAM_FLAGS if column == 6 => {
                        if fields.peek().is_none() {
                            let len = record.encode_utf16().count();
                            let start = len - field.encode_utf16().count();
                            return Err(substring_error(start, -1, len));
                        }
                        let mut length = 0_i32;
                        let mut start = 0;
                        for (i, op) in field.char_indices() {
                            if op > '9' {
                                if matches!(op, 'M' | 'D' | 'N') {
                                    length = length.wrapping_add(number(&field[start..i])?);
                                }
                                start = i + op.len_utf8();
                            }
                        }
                        interval.end = interval.beg.wrapping_add(length);
                    }
                    TabixFormat::VCF_FLAGS if column == 4 && !field.is_empty() => {
                        interval.end = interval
                            .beg
                            .wrapping_add(field.encode_utf16().count() as i32);
                    }
                    TabixFormat::VCF_FLAGS if column == 8 => {
                        let end = field
                            .strip_prefix("END=")
                            .or_else(|| field.split_once(";END=").map(|(_, s)| s));
                        if let Some(value) = end {
                            let n = value.find(';').filter(|&i| i > 0).unwrap_or(value.len());
                            interval.end = number(&value[..n])?;
                        }
                        // FORMAT and sample columns do not enter the VCF interval.
                        if format.sequenceColumn <= column && format.startPositionColumn <= column {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(interval)
    }
}

impl ReferenceIndex {
    fn read(input: &mut TabixFields<'_, '_>) -> io::Result<Self> {
        let mut reference = Self::default();
        let bins = input.int()?;
        if bins < 0 {
            return Err(unchecked(
                "java.lang.IllegalArgumentException",
                format!("Illegal initial capacity: {bins}"),
            ));
        }
        for _ in 0..bins {
            if input.ended {
                // All further bins have the number 0 and no chunks.
                reference.bins.insert(0, Vec::new());
                break;
            }
            let bin = input.int()?;
            let length = input.length(4)?;
            let mut chunks = Vec::new();
            for _ in 0..length {
                // Chunks of zeros are never searched.
                if input.ended {
                    break;
                }
                chunks.push(TPair64::new(input.long()?, input.long()?));
            }
            reference.bins.insert(bin, chunks);
        }
        reference.linear_length = input.length(8)?;
        while reference.linear.len() < reference.linear_length && !input.ended {
            reference.linear.push(input.long()?);
        }
        Ok(reference)
    }

    /// The entry of a window, or the last one for a window behind them.
    fn minimum_offset(&self, window: usize) -> i64 {
        let last = self.linear_length.saturating_sub(1);
        self.linear.get(window.min(last)).copied().unwrap_or(0)
    }

    fn query(&self, beg: i32, end: i32) -> Vec<TPair64> {
        if beg < 0 || end <= beg {
            return Vec::new();
        }
        let min_offset = self.minimum_offset((beg >> 14) as usize);
        let mut chunks = Vec::new();
        let mut collect = |bin| {
            if let Some(items) = self.bins.get(&bin) {
                chunks.extend(
                    items
                        .iter()
                        .copied()
                        .filter(|p| TabixUtils::less64(min_offset, p.v)),
                );
            }
        };
        collect(0);
        let last = end.min(GenomicIndexUtil::BIN_GENOMIC_SPAN) - 1;
        for (level, shift) in GenomicIndexUtil::LEVEL_STARTS[1..]
            .iter()
            .zip([26, 23, 20, 17, 14])
        {
            for bin in level + (beg >> shift)..=level + (last >> shift) {
                collect(bin);
            }
        }
        chunks.sort_by_key(|p| p.u as u64);
        // Remove contained chunks, cut overlaps, then merge neighboring
        // virtual offsets that share a compressed block.
        let mut max_end = None;
        chunks.retain(|p| {
            if max_end.is_none_or(|end| TabixUtils::less64(end, p.v)) {
                max_end = Some(p.v);
                true
            } else {
                false
            }
        });
        for i in 1..chunks.len() {
            if !TabixUtils::less64(chunks[i - 1].v, chunks[i].u) {
                chunks[i - 1].v = chunks[i].u;
            }
        }
        chunks.dedup_by(|next, previous| {
            if previous.v >> 16 == next.u >> 16 {
                previous.v = next.v;
                true
            } else {
                false
            }
        });
        chunks
    }
}

/// Iterator over a reader's single BGZF cursor. nextLine preserves Java's
/// nullable next result. The Rust iterator yields an I/O failure once.
pub struct TabixIterator<'r, 'a> {
    input: &'r mut BlockCompressedInputStream<'a>,
    index: &'r Index,
    target: TIntv,
    standard_vcf: bool,
    target_name: Option<&'r str>,
    chunks: Vec<TPair64>,
    next_chunk: usize,
    current: i64,
    eof: bool,
    failed: bool,
}

impl TabixIterator<'_, '_> {
    pub fn nextLine(&mut self) -> io::Result<Option<String>> {
        if self.eof {
            return Ok(None);
        }
        loop {
            if self.current == 0
                || self.next_chunk == 0
                || !TabixUtils::less64(self.current, self.chunks[self.next_chunk - 1].v)
            {
                let Some(chunk) = self.chunks.get(self.next_chunk) else {
                    break;
                };
                if self.next_chunk == 0 || self.chunks[self.next_chunk - 1].v != chunk.u {
                    self.input.seek(chunk.u)?;
                    self.current = self.input.filePointer()?;
                }
                self.next_chunk += 1;
            }
            // Borrow ASCII records in one BGZF block until the range check.
            // Keep readLineFrom for split blocks, non-ASCII bytes and unterminated
            // lines. Only LF terminates a record, and CR is part of its contents.
            let line = if let Some((line, current)) = self.input.takeBufferedWithPointer(|bytes| {
                let end = memchr::memchr(b'\n', bytes)?;
                let prefix = &bytes[..end];
                if !prefix.is_ascii() {
                    return None;
                }
                Some((end + 1, std::str::from_utf8(prefix).ok()?))
            }) {
                self.current = current;
                Cow::Borrowed(line)
            } else if let Some(line) = TabixReader::readLineFrom(self.input)? {
                self.current = self.input.filePointer()?;
                Cow::Owned(line)
            } else {
                break;
            };
            if line.is_empty()
                || line.encode_utf16().next() == Some(self.index.format.metaCharacter)
            {
                continue;
            }
            let block = if self.standard_vcf && matches!(&line, Cow::Borrowed(_)) {
                self.index
                    .reference_block(&line, self.target.tid, &mut self.target_name)
            } else {
                None
            };
            let record = match block {
                Some(interval) => interval,
                None => self.index.interval(&line)?,
            };
            if record.tid != self.target.tid || record.beg >= self.target.end {
                break;
            }
            if record.end > self.target.beg {
                return Ok(Some(line.into_owned()));
            }
        }
        self.eof = true;
        Ok(None)
    }
}

impl Iterator for TabixIterator<'_, '_> {
    type Item = io::Result<String>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        match self.nextLine() {
            Ok(value) => value.map(Ok),
            Err(err) => {
                self.failed = true;
                Some(Err(err))
            }
        }
    }
}
