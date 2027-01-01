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
        util::{BlockCompressedInputStream, FileExtensions, FormatUtil},
        GenomicIndexUtil,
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

// Most bins contain one chunk. Keep that pair inline rather than
// allocating a separate vector for it. Duplicate bin IDs still replace
// and drop the previous entry immediately.
enum BinChunks {
    One(TPair64),
    List(Vec<TPair64>),
}

impl BinChunks {
    fn pairs(&self) -> &[TPair64] {
        match self {
            Self::One(pair) => std::slice::from_ref(pair),
            Self::List(pairs) => pairs,
        }
    }
}

// Ordered bin IDs can be appended directly as they arrive. Keep exact
// lookup semantics for unsorted input and duplicates by switching to the
// ordinary map on the first non-increasing ID, before inserting that bin.
enum Bins {
    Ordered(Vec<(i32, BinChunks)>),
    Unordered(HashMap<i32, BinChunks>),
}

impl Default for Bins {
    fn default() -> Self { Self::Ordered(Vec::new()) }
}

impl Bins {
    fn insert(&mut self, id: i32, chunks: BinChunks) {
        match self {
            Self::Ordered(rows) if rows.last().is_none_or(|last| last.0 < id) => {
                rows.push((id, chunks));
            }
            Self::Ordered(rows) => {
                let mut map: HashMap<_, _> = std::mem::take(rows).into_iter().collect();
                map.insert(id, chunks);
                *self = Self::Unordered(map);
            }
            Self::Unordered(map) => {
                map.insert(id, chunks);
            }
        }
    }

    fn get(&self, id: &i32) -> Option<&BinChunks> {
        match self {
            Self::Ordered(rows) => {
                let i = rows.binary_search_by_key(id, |row| row.0).ok()?;
                Some(&rows[i].1)
            }
            Self::Unordered(map) => map.get(id),
        }
    }
}

#[derive(Default)]
struct ReferenceIndex {
    bins: Bins,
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
    // Java parses decimal digits from the Basic Multilingual Plane.
    // Keep native parsing on the ordinary ASCII path.
    s.parse().or_else(|_| {
        if s.is_ascii() {
            Err(invalid(format!("For input string: \"{s}\"")))
        } else {
            FormatUtil::new().parseInt(s).map_err(invalid)
        }
    })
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
        Self::withIndexTarget(file_path, index_path, None)
    }

    pub(crate) fn withIndexTarget(
        file_path: &str,
        index_path: Option<&str>,
        target: Option<&str>,
    ) -> io::Result<Self> {
        Self::fromSeekableTarget(
            file_path,
            index_path,
            SeekableBufferedStream::new(open(file_path)?),
            target,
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
        Self::fromSeekableTarget(file_path, index_path, stream, None)
    }

    fn fromSeekableTarget(
        file_path: &str,
        index_path: Option<&str>,
        stream: impl SeekableStream + 'a,
        target: Option<&str>,
    ) -> io::Result<Self> {
        let default_index;
        let path = if let Some(path) = index_path {
            path
        } else {
            default_index = ParsingUtils::appendToPath(file_path, FileExtensions::TABIX_INDEX);
            &default_index
        };
        let index = SeekableBufferedStream::withBufferSize(open(path)?, 128000)?;
        Self::fromStreamsTarget(file_path, stream, index, target)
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
        Self::fromStreamsTarget(file_path, stream, index_stream, None)
    }

    fn fromStreamsTarget(
        file_path: &str,
        stream: impl SeekableStream + 'a,
        index_stream: impl SeekableStream,
        target: Option<&str>,
    ) -> io::Result<Self> {
        let input = BlockCompressedInputStream::fromSeekable(stream);
        let mut raw = BlockCompressedInputStream::fromSeekable(index_stream);
        let index = Index::read(&mut raw, target)?;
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

impl Index {
    fn read(input: &mut BlockCompressedInputStream<'_>, target: Option<&str>) -> io::Result<Self> {
        // The structural decoder requires complete fields and grows its
        // collections as entries arrive. This prevents a truncated file
        // from fabricating arbitrarily many entries from EOF padding.
        // Read a complete scalar from the current BGZF member when it
        // is already decoded. A miss leaves the cursor unchanged, so the
        // original read_exact path owns boundaries, truncation and errors.
        #[inline]
        fn field<const N: usize>(input: &mut BlockCompressedInputStream<'_>) -> io::Result<[u8; N]> {
            if let Some(value) = input.takeBuffered(|data| Some((N, *data.first_chunk::<N>()?))) {
                return Ok(value);
            }
            let mut value = [0; N];
            input.read_exact(&mut value)?;
            Ok(value)
        }
        fn int(input: &mut BlockCompressedInputStream<'_>) -> io::Result<i32> {
            Ok(i32::from_le_bytes(field(input)?))
        }
        fn long(input: &mut BlockCompressedInputStream<'_>) -> io::Result<i64> {
            Ok(i64::from_le_bytes(field(input)?))
        }
        fn count(input: &mut BlockCompressedInputStream<'_>) -> io::Result<i32> {
            let n = int(input)?;
            if n < 0 {
                Err(invalid(n.to_string()))
            } else {
                Ok(n)
            }
        }

        // Chunk endpoints and linear offsets are opaque 64-bit values. Consume
        // all words, including split words, without allocating for other IDs.
        fn consume_words(input: &mut BlockCompressedInputStream<'_>, mut count: usize) -> io::Result<()> {
            while count != 0 {
                if let Some(n) = input.takeBuffered(|data| {
                    let n = (data.len() / 8).min(count);
                    (n != 0).then_some((n * 8, n))
                }) {
                    count -= n;
                } else {
                    long(input)?;
                    count -= 1;
                }
            }
            Ok(())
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
        // Resolve after parsing every name, using the same last-ID rule as
        // chr2tid. An absent target still requires a full index validation.
        let requested = target.map(|name| names.get(name).copied().unwrap_or(-1));
        let mut sequences = Vec::new();
        for tid in 0..references {
            let mut reference = ReferenceIndex::default();
            let bins = count(input)?;
            if requested.is_some_and(|id| id != tid) {
                for _ in 0..bins {
                    int(input)?;
                    let chunks = count(input)?;
                    consume_words(input, chunks as usize * 2)?;
                }
                let offsets = count(input)?;
                consume_words(input, offsets as usize)?;
                sequences.push(reference);
                continue;
            }
            // Cap reservations independently of declared sizes. Grow
            // only as complete entries arrive.
            reference.bins = Bins::Ordered(Vec::with_capacity((bins as usize).min(4096)));
            for _ in 0..bins {
                // A one-chunk bin occupies exactly 24 bytes. On a split
                // BGZF member or any other count, leave the cursor untouched
                // and preserve the original scalar checks and error order.
                if let Some((bin, pair)) = input.takeBuffered(|data| {
                    let bytes = data.first_chunk::<24>()?;
                    if bytes[4..8] != 1i32.to_le_bytes() { return None; }
                    let bin = i32::from_le_bytes(bytes[..4].try_into().ok()?);
                    let start = i64::from_le_bytes(bytes[8..16].try_into().ok()?);
                    let end = i64::from_le_bytes(bytes[16..24].try_into().ok()?);
                    Some((24, (bin, TPair64::new(start, end))))
                }) {
                    reference.bins.insert(bin, BinChunks::One(pair));
                    continue;
                }
                let bin = int(input)?;
                let n = count(input)?;
                let chunks = if n == 1 {
                    BinChunks::One(TPair64::new(long(input)?, long(input)?))
                } else {
                    let mut list = Vec::with_capacity((n as usize).min(8));
                    for _ in 0..n {
                        list.push(TPair64::new(long(input)?, long(input)?));
                    }
                    BinChunks::List(list)
                };
                reference.bins.insert(bin, chunks);
            }
            let offsets = count(input)?;
            reference.linear.reserve((offsets as usize).min(4096));
            while reference.linear.len() < offsets as usize {
                let remain = offsets as usize - reference.linear.len();
                // Only complete little-endian words can be borrowed.
                // Finish a word split across members with the normal read.
                if let Some(words) = input.takeBuffered(|data| {
                    let (words, _) = data.as_chunks::<8>();
                    let n = words.len().min(remain);
                    (n != 0).then_some((n * 8, &words[..n]))
                }) {
                    reference.linear.extend(words.iter().copied().map(i64::from_le_bytes));
                } else {
                    reference.linear.push(long(input)?);
                }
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

    /// Standard VCF only. The single END value overrides the one-base REF
    /// length. Parse both coordinates on every row. Any other shape or parse
    /// failure goes through interval(), including its original diagnostics.
    fn reference_block<'r>(
        &'r self,
        line: &str,
        tid: i32,
        target_name: &mut Option<&'r str>,
    ) -> Option<(TIntv, Option<(usize, usize, i32, i32)>)> {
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
        let (end, suffix) = info.split_once('\t')?;
        let first_digit = |v: &str| matches!(v.as_bytes().first(), Some(b'1'..=b'9'));
        let start = pos.parse::<i32>().ok()?;
        let stop = end.parse::<i32>().ok()?;
        let interval = TIntv { tid, beg: start.wrapping_sub(1).max(0), end: stop };
        // The text codec requires canonical positive coordinates. Keep
        // textual signs, leading zeros and reversed ranges on its normal path.
        let checked = if first_digit(pos) && first_digit(end) && stop >= start {
            Some((target_name.as_ref()?.len(), line.len() - suffix.len(), start, stop))
        } else {
            None
        };
        Some((interval, checked))
    }

    /// Only for canonical, ASCII tabix VCF rows from one buffered block.
    /// Unknown fields, special END handling and invalid positions use the
    /// full interval parser with its original diagnostics.
    fn plain_vcf_interval(&self, line: &str, target: Option<&str>, tid: i32) -> Option<TIntv> {
        let rest = line.strip_prefix(target?)?.strip_prefix('\t')?;
        let mut tabs = memchr::memchr_iter(b'\t', rest.as_bytes());
        let pos_end = tabs.next()?;
        let start = rest[..pos_end].parse::<i32>().ok()?;
        let reference = tabs.next()? + 1;
        let length = tabs.next()?.checked_sub(reference)?;
        let info_start = tabs.nth(2)? + 1;
        let info_end = tabs.next().unwrap_or(rest.len());
        let info = &rest[info_start..info_end];
        if memchr::memmem::find(info.as_bytes(), b"END=").is_some() { return None; }
        let beg = start.wrapping_sub(1).max(0);
        let end = if length == 0 { start.max(1) } else { beg.wrapping_add(length as i32) };
        Some(TIntv { tid, beg, end })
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
    // Visit the same bins in the same order as TabixReader.reg2bins.
    // The public query rejects negative starts before enumerating bins.
    #[inline]
    fn reg2bins(beg: i32, end: i32, mut collect: impl FnMut(i32)) {
        if beg >= end {
            return;
        }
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
    }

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
        let collect = |bin| {
            if let Some(items) = self.bins.get(&bin) {
                chunks.extend(
                    items.pairs()
                        .iter()
                        .copied()
                        .filter(|p| TabixUtils::less64(min_offset, p.v)),
                );
            }
        };
        Self::reg2bins(beg, end, collect);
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
        Ok(self.next_indexed_line()?.map(|(text, _)| text))
    }

    // An optional hint belongs to this returned String only. Never retain
    // positions or a borrowed slice across a BGZF refill or failed lookup.
    pub(crate) fn next_indexed_line(
        &mut self,
    ) -> io::Result<Option<(String, Option<(usize, usize, i32, i32)>)>> {
        self.next_indexed_with(String::new())
    }

    // The caller can donate a line whose previous record has been released.
    // Long, split and non-ASCII lines keep their original owned allocation.
    pub(crate) fn next_indexed_with(
        &mut self,
        mut reusable: String,
    ) -> io::Result<Option<(String, Option<(usize, usize, i32, i32)>)>> {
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
            // Borrow ASCII records in one BGZF block until the range check.
            // Keep readLineFrom for split blocks, non-ASCII bytes and unterminated
            // lines. Only LF terminates a record, and CR is part of its contents.
            let line = if let Some((line, current)) = self.input.takeAsciiLineWithPointer() {
                self.current = current;
                Cow::Borrowed(line)
            } else if let Some(line) = TabixReader::readLineFrom(self.input)? {
                self.current = self.input.getFilePointer();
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
                    // Ordinary VCF rows share the interval optimization only.
                    // They do not carry a checked reference-block prefix.
                    .or_else(|| self.index.plain_vcf_interval(&line, self.target_name, self.target.tid)
                        .map(|range| (range, None)))
            } else {
                None
            };
            let (record, checked) = match block {
                Some(interval) => interval,
                None => (self.index.interval(&line)?, None),
            };
            if record.tid != self.target.tid || record.beg >= self.target.end {
                break;
            }
            if record.end > self.target.beg {
                let text = match line {
                    Cow::Borrowed(text) if reusable.capacity() >= text.len()
                        && reusable.capacity() <= 4096 => {
                        reusable.clear();
                        reusable.push_str(text);
                        reusable
                    }
                    other => other.into_owned(),
                };
                return Ok(Some((text, checked)));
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
