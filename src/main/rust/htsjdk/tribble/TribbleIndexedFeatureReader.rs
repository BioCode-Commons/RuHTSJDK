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

//! Sequential and indexed traversal of local Tribble feature files. The
//! optional index is loaded lazily. A query borrows the shared file handle
//! and restricts each decoder source to the corresponding byte block.
#![allow(non_snake_case)]

use super::{
    index::{Block, Index, IndexFactory},
    readers::PositionalBufferedStream,
    util::ParsingUtils,
    AbstractFeatureReader, CloseableTribbleIterator, EmptyIterator, FeatureCodec,
    FeatureCodecHeader, FeatureReader, Tribble, TribbleException,
};
use crate::htsjdk::samtools::util::{
    CloseableIterator, FileExtensions, IteratorError, Locatable, RuntimeIOException,
};
use flate2::read::MultiGzDecoder;
use std::{
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
};

// Index also exposes generic serialization operations. Only the lookup
// methods need dynamic dispatch when the index type is determined at open.
trait Lookup {
    fn names(&self) -> Vec<&str>;
    fn contains(&self, chr: &str) -> bool;
    fn blocks(&self, chr: &str, start: i32, end: i32) -> io::Result<Vec<Block>>;
}
impl<I: Index> Lookup for I {
    fn names(&self) -> Vec<&str> {
        self.getSequenceNames()
    }
    fn contains(&self, chr: &str) -> bool {
        self.containsChromosome(chr)
    }
    fn blocks(&self, chr: &str, start: i32, end: i32) -> io::Result<Vec<Block>> {
        self.getBlocks(chr, start, end)
    }
}

struct Input<'a>(PositionalBufferedStream<Box<dyn Read + 'a>>);

impl Read for Input<'_> {
    // HTSJDK fills the codec's request across gzip members. If a refill
    // fails, the codec must not see the prefix of that failed read.
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let len = dst.len().min(i32::MAX as usize);
        let n = self.0.readRange(dst, 0, len).map_err(|error| {
            // A short gzip trailer gives a bare EOF. Keep any more specific
            // diagnostics supplied by the underlying reader intact.
            if error.kind() == io::ErrorKind::UnexpectedEof && error.get_ref().is_none() {
                io::Error::new(
                    error.kind(),
                    RuntimeIOException::withMessageAndCause("java.io.EOFException", error),
                )
            } else {
                error
            }
        })?;
        Ok(n.max(0) as usize)
    }
}

fn open(path: &str, header: bool) -> io::Result<Input<'static>> {
    let file = ParsingUtils::openInputStream(path)?;
    let compressed = AbstractFeatureReader::hasBlockCompressedExtension(path);
    let stream: Box<dyn Read> = if compressed {
        Box::new(MultiGzDecoder::new(BufReader::with_capacity(
            if header { 8192 } else { 512_000 },
            file,
        )))
    } else {
        Box::new(file)
    };
    PositionalBufferedStream::withBufferSize(
        stream,
        if compressed && !header { 1000 } else { 512_000 },
    )
    .map(Input)
}

pub struct TribbleIndexedFeatureReader<C: FeatureCodec> {
    path: String,
    codec: C,
    header: FeatureCodecHeader<C::Header>,
    index: Option<Box<dyn Lookup>>,
    need_check: bool,
    seekable: QueryStream,
}

impl<C: FeatureCodec> TribbleIndexedFeatureReader<C> {
    pub fn new(file: &str, codec: C, require_index: bool) -> io::Result<Self> {
        Self::withFileWrappers(file, codec, require_index, None, None)
    }

    /// In this overload an explicitly required index is opened before
    /// parsing the feature header. Local paths bypass channel wrappers.
    pub fn withFileWrappers(
        file: &str,
        codec: C,
        require_index: bool,
        _wrapper: Option<fn(File) -> File>,
        _index_wrapper: Option<fn(File) -> File>,
    ) -> io::Result<Self> {
        let path = codec.getPathToDataFile(file).map_err(io::Error::other)?;
        let mut reader = Self {
            path,
            codec,
            header: FeatureCodecHeader::EMPTY_HEADER,
            index: None,
            need_check: true,
            seekable: QueryStream::default(),
        };
        if require_index {
            reader.requireIndex()?;
        }
        reader.header = reader
            .readHeader()
            .map_err(|e| AbstractFeatureReader::headerError(&reader.path, e))?;
        Ok(reader)
    }

    pub fn withIndexFile(
        file: &str,
        index_file: Option<&str>,
        codec: C,
        require_index: bool,
    ) -> io::Result<Self> {
        Self::withWrappers(file, index_file, codec, require_index, None, None)
    }

    /// With an explicit index resource the header is parsed first. A
    /// missing resource falls back to the default index lookup.
    pub fn withWrappers(
        file: &str,
        index_file: Option<&str>,
        codec: C,
        require_index: bool,
        wrapper: Option<fn(File) -> File>,
        index_wrapper: Option<fn(File) -> File>,
    ) -> io::Result<Self> {
        let mut reader = Self::withFileWrappers(file, codec, false, wrapper, index_wrapper)?;
        if let Some(index) = index_file {
            if ParsingUtils::resourceExists(index)? {
                reader.index = Some(Box::new(IndexFactory::loadIndex(index)?));
                reader.need_check = false;
                return Ok(reader);
            }
        }
        if require_index {
            reader.requireIndex()?;
        }
        Ok(reader)
    }

    pub fn withIndex<I: Index + 'static>(file: &str, codec: C, index: I) -> io::Result<Self> {
        let mut reader = Self::new(file, codec, false)?;
        reader.index = Some(Box::new(index));
        reader.need_check = false;
        Ok(reader)
    }

    fn requireIndex(&mut self) -> io::Result<()> {
        self.loadIndex()?;
        if self.index.is_none() {
            return Err(io::Error::other(TribbleException::new(format!(
                "An index is required, but none found with file ending {}",
                FileExtensions::TRIBBLE_INDEX
            ))));
        }
        Ok(())
    }

    fn loadIndex(&mut self) -> io::Result<()> {
        let index = Tribble::indexFile(&self.path);
        for resource in [&index, &ParsingUtils::appendToPath(&index, ".gz")] {
            if ParsingUtils::resourceExists(resource)? {
                self.index = Some(Box::new(IndexFactory::loadIndex(resource)?));
                break;
            }
        }
        self.need_check = false;
        Ok(())
    }

    fn readHeader(&mut self) -> io::Result<FeatureCodecHeader<C::Header>> {
        let mut source = self.codec.makeSourceFromStream(open(&self.path, true)?)?;
        self.codec.readHeader(&mut source)
    }
}

impl<C: FeatureCodec> FeatureReader for TribbleIndexedFeatureReader<C> {
    type Record = C::Record;
    type Header = C::Header;

    fn hasIndex(&mut self) -> io::Result<bool> {
        if self.index.is_none() && self.need_check {
            self.loadIndex().map_err(|e| {
                if e.get_ref().is_some_and(|p| p.is::<TribbleException>()) {
                    e
                } else {
                    io::Error::other(TribbleException::withMessageAndCause(
                        format!("Error loading index file: {e}"),
                        e,
                    ))
                }
            })?;
        }
        Ok(self.index.is_some())
    }

    fn getSequenceNames(&mut self) -> io::Result<Vec<&str>> {
        self.hasIndex()?;
        Ok(self.index.as_ref().map_or_else(Vec::new, |i| i.names()))
    }
    fn getHeader(&self) -> Option<&C::Header> {
        self.header.getHeaderValue()
    }

    fn query(
        &mut self,
        chr: &str,
        start: i32,
        end: i32,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        self.hasIndex()?;
        let index = self.index.as_ref().ok_or_else(|| {
            io::Error::other(TribbleException::new(format!(
                "Index not found for: {}",
                self.path
            )))
        })?;
        if !index.contains(chr) {
            return Ok(Box::new(EmptyIterator::<C::Record>::new()));
        }
        let blocks = index.blocks(chr, start.wrapping_sub(1), end)?;
        let file = self.seekable.getSeekableStream(&self.path)?;
        let query = Query {
            file,
            blocks: blocks.into_iter(),
            chr: chr.to_owned(),
            alias: None,
            start,
            end,
        };
        let cursor = TribbleFeatureIterator::query(&self.path, &mut self.codec, query)?;
        Ok(Box::new(cursor))
    }

    fn iterator(&mut self) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        let mut input = open(&self.path, false)?;
        // Header parsing may initialize a stateful codec. Replaying readHeader
        // here would reset it. Skip only the bytes recorded by the codec.
        input.0.skip(self.header.getHeaderEnd())?;
        Ok(Box::new(TribbleFeatureIterator::whole(
            &self.path,
            &mut self.codec,
            input,
        )?))
    }

    fn close(&mut self) -> io::Result<()> {
        self.seekable.close();
        Ok(())
    }
}

// The local branch of reuseStreamInQuery retains one handle across queries.
// Closing an unopened reader still permits the first query to open it.
#[derive(Default)]
struct QueryStream {
    file: Option<File>,
    closed: bool,
}

impl QueryStream {
    fn getSeekableStream(&mut self, path: &str) -> io::Result<Option<&File>> {
        if self.file.is_none() && !self.closed {
            self.file = Some(ParsingUtils::openInputStream(path)?);
        }
        Ok(self.file.as_ref())
    }

    fn close(&mut self) {
        if self.file.take().is_some() {
            self.closed = true;
        }
    }
}

struct Query<'a> {
    file: Option<&'a File>,
    blocks: std::vec::IntoIter<Block>,
    chr: String,
    alias: Option<String>,
    start: i32,
    end: i32,
}

impl<'a> Query<'a> {
    fn nextBlock(&mut self) -> io::Result<Option<Input<'a>>> {
        for block in self.blocks.by_ref() {
            let size = block.getSize();
            if size <= 0 {
                continue;
            }
            // Java first touches the cached stream when seeking a positive
            // block. A query with no such block still returns an empty cursor.
            let mut file = self
                .file
                .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream Closed"))?;
            let start = u64::try_from(block.getStartPosition())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Negative seek offset"))?;
            file.seek(SeekFrom::Start(start))?;
            // A Take view limits a decoder to the given block. Dropping the
            // view leaves the parent file available for the next seek.
            let bytes: Box<dyn Read + 'a> = Box::new(file.take(size as u64));
            return PositionalBufferedStream::withBufferSize(bytes, size.min(2_000_000) as i32)
                .map(|stream| Some(Input(stream)));
        }
        Ok(None)
    }
}

/// Sequential and query cursors share lookahead and decode error reporting.
/// Only the query cursor switches blocks and applies interval filtering.
pub struct TribbleFeatureIterator<'a, C: FeatureCodec> {
    path: &'a str,
    codec: &'a mut C,
    query: Option<Query<'a>>,
    source: Option<C::Source<Input<'a>>>,
    current: Option<C::Record>,
}

impl<'a, C: FeatureCodec> TribbleFeatureIterator<'a, C> {
    fn whole(path: &'a str, codec: &'a mut C, input: Input<'a>) -> io::Result<Self> {
        let source = Some(codec.makeSourceFromStream(input)?);
        let mut cursor = Self {
            path,
            codec,
            query: None,
            source,
            current: None,
        };
        cursor.readNextRecord(None)?;
        Ok(cursor)
    }

    fn query(path: &'a str, codec: &'a mut C, query: Query<'a>) -> io::Result<Self> {
        let mut cursor = Self {
            path,
            codec,
            query: Some(query),
            source: None,
            current: None,
        };
        cursor.advanceBlock()?;
        cursor.readNextRecord(None)?;
        // The first matching feature establishes a possible contig alias.
        if let Some(query) = &mut cursor.query {
            query.alias = match &cursor.current {
                Some(f) => f.getContig().map(str::to_owned),
                None => Some(query.chr.clone()),
            };
        }
        Ok(cursor)
    }

    fn advanceBlock(&mut self) -> io::Result<()> {
        let Some(query) = &mut self.query else {
            return Ok(());
        };
        if let Some(input) = query.nextBlock()? {
            self.source = Some(self.codec.makeSourceFromStream(input)?);
        } else if let Some(mut source) = self.source.take() {
            self.codec.close(&mut source);
        }
        Ok(())
    }

    fn readNextRecord(&mut self, previous: Option<&C::Record>) -> io::Result<()> {
        while let Some(source) = &mut self.source {
            if !self.codec.isDone(source)? {
                let feature = self.codec.decode(source).map_err(|e| {
                    AbstractFeatureReader::decodeError(self.path, e, || {
                        let source = "LineIteratorImpl(SynchronousLineReader)";
                        if let Some(last) = previous {
                            format!(
                                "Error parsing {source} just after record at: {}:{}-{}",
                                last.getContig().unwrap_or("null"),
                                last.getStart(),
                                last.getEnd()
                            )
                        } else if let Some(q) = &self.query {
                            format!(
                                "Error parsing {source} at the first queried after {}:{}",
                                q.alias.as_deref().unwrap_or(&q.chr),
                                q.start
                            )
                        } else {
                            format!("Error parsing {source} at the first record")
                        }
                    })
                })?;
                let Some(feature) = feature else { continue };
                if let Some(q) = &self.query {
                    if feature.getStart() <= q.end
                        && q.alias
                            .as_deref()
                            .is_none_or(|alias| feature.getContig() == Some(alias))
                    {
                        if feature.getEnd() < q.start {
                            continue;
                        }
                        self.current = Some(feature);
                        return Ok(());
                    }
                } else {
                    self.current = Some(feature);
                    return Ok(());
                }
            }
            if self
                .query
                .as_ref()
                .is_none_or(|query| query.blocks.len() == 0)
            {
                break;
            }
            self.advanceBlock()?;
        }
        Ok(())
    }
}

impl<C: FeatureCodec> Iterator for TribbleFeatureIterator<'_, C> {
    type Item = io::Result<C::Record>;
    fn next(&mut self) -> Option<Self::Item> {
        let record = self.current.take()?;
        Some(match self.readNextRecord(Some(&record)) {
            Ok(()) => Ok(record),
            Err(e) => Err(AbstractFeatureReader::nextError(&record, e)),
        })
    }
}
impl<C: FeatureCodec> CloseableIterator for TribbleFeatureIterator<'_, C> {
    fn hasNext(&mut self) -> bool {
        self.current.is_some()
    }
    fn close(&mut self) {
        if let Some(source) = &mut self.source {
            self.codec.close(source);
        }
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        let message = if self.query.is_some() {
            "Remove is not supported."
        } else {
            "Remove is not supported in Iterators"
        };
        Err(IteratorError::UnsupportedOperationException(Some(message)))
    }
}
