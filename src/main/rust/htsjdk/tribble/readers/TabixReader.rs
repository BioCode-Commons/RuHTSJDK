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
        util::{BlockCompressedInputStream, FileExtensions},
        GenomicIndexUtil,
    },
    tribble::{
        index::tabix::TabixFormat,
        util::{local_path, ParsingUtils, TIntv, TPair64, TabixUtils},
    },
};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    fs::File,
    io::{self, Read},
};

#[derive(Default)]
struct ReferenceIndex {
    bins: HashMap<i32, Vec<TPair64>>,
    linear: Vec<i64>,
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
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn number(s: &str) -> io::Result<i32> {
    s.parse()
        .map_err(|_| invalid(format!("For input string: \"{s}\"")))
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
        Self::fromStreams(file_path, stream, index)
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
        let input = BlockCompressedInputStream::fromSeekable(stream);
        let mut raw = BlockCompressedInputStream::fromSeekable(index_stream);
        let index = Index::read(&mut raw)?;
        raw.close()?;
        Ok(Self {
            file_path: file_path.to_owned(),
            input,
            index,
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
                invalid(format!(
                    "Range [{}, {}) out of bounds for length {}",
                    region[..start].encode_utf16().count(),
                    region[..end].encode_utf16().count(),
                    region.encode_utf16().count()
                ))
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
        let chunks = self
            .index
            .sequences
            .get(tid as usize)
            .map_or_else(Vec::new, |r| r.query(beg, end));
        TabixIterator {
            input: &mut self.input,
            index: &self.index,
            target: TIntv { tid, beg, end },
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

impl Index {
    fn read(input: &mut BlockCompressedInputStream<'_>) -> io::Result<Self> {
        // The structural decoder requires complete fields and grows its
        // collections as entries arrive. This prevents a truncated file
        // from fabricating arbitrarily many entries from EOF padding.
        fn int(input: &mut impl Read) -> io::Result<i32> {
            let mut field = [0; 4];
            input.read_exact(&mut field)?;
            Ok(i32::from_le_bytes(field))
        }
        fn long(input: &mut impl Read) -> io::Result<i64> {
            let mut field = [0; 8];
            input.read_exact(&mut field)?;
            Ok(i64::from_le_bytes(field))
        }
        fn count(input: &mut impl Read) -> io::Result<i32> {
            let n = int(input)?;
            if n < 0 {
                Err(invalid(n.to_string()))
            } else {
                Ok(n)
            }
        }

        input.read_exact(&mut [0; 4])?;
        let references = count(input)?;
        let format = TabixFormat::withColumns(
            int(input)?,
            int(input)?,
            int(input)?,
            int(input)?,
            int(input)? as u16,
            int(input)?,
        );
        let mut names = HashMap::new();
        for (i, (name, _)) in TabixUtils::read_names(input)?.into_iter().enumerate() {
            if i >= references as usize {
                return Err(invalid(format!(
                    "Index {i} out of bounds for length {references}"
                )));
            }
            names.insert(name, i as i32);
        }
        let mut sequences = Vec::new();
        for _ in 0..references {
            let mut reference = ReferenceIndex::default();
            for _ in 0..count(input)? {
                let bin = int(input)?;
                let mut chunks = Vec::new();
                for _ in 0..count(input)? {
                    chunks.push(TPair64::new(long(input)?, long(input)?));
                }
                reference.bins.insert(bin, chunks);
            }
            for _ in 0..count(input)? {
                reference.linear.push(long(input)?);
            }
            sequences.push(reference);
        }
        Ok(Self {
            format,
            names,
            sequences,
        })
    }

    fn chr2tid(&self, chr: &str) -> i32 {
        self.names.get(chr).copied().unwrap_or(-1)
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
                            return Err(invalid(format!(
                                "Range [{start}, -1) out of bounds for length {len}"
                            )));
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
                    }
                    _ => {}
                }
            }
        }
        Ok(interval)
    }
}

impl ReferenceIndex {
    fn query(&self, beg: i32, end: i32) -> Vec<TPair64> {
        if beg < 0 || end <= beg {
            return Vec::new();
        }
        let min_offset = self
            .linear
            .get((beg >> 14) as usize)
            .or_else(|| self.linear.last())
            .copied()
            .unwrap_or(0);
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
                    self.current = self.input.getFilePointer();
                }
                self.next_chunk += 1;
            }
            let Some(line) = TabixReader::readLineFrom(self.input)? else {
                break;
            };
            self.current = self.input.getFilePointer();
            if line.is_empty()
                || line.encode_utf16().next() == Some(self.index.format.metaCharacter)
            {
                continue;
            }
            let record = self.index.interval(&line)?;
            if record.tid != self.target.tid || record.beg >= self.target.end {
                break;
            }
            if record.end > self.target.beg {
                return Ok(Some(line));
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
