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
    lines_ahead::{RecordsAhead, Start},
    readers::PositionalBufferedStream,
    util::ParsingUtils,
    AbstractFeatureReader, BufferedScan, CloseableTribbleIterator, CodecSource, EmptyIterator,
    FeatureCodec, FeatureCodecHeader, FeatureReader, Tribble, TribbleException,
};
use crate::htsjdk::samtools::util::{
    input_warnings, CloseableIterator, FileExtensions, GzipReader, IteratorError, Locatable,
    RuntimeIOException,
};
use java_behavior::stream_buffering::{Available, BufferedInput, BUFFER_SIZE};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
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

/// The stream of `Files.newInputStream` over a pipe. A buffer above it that has
/// too little for a request asks how much is available. A channel needs its
/// position for that, so the reader fails there.
struct ChannelOfPipe(File);

impl Read for ChannelOfPipe {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}
impl Available for ChannelOfPipe {
    fn available(&mut self) -> io::Result<usize> {
        Err(illegal_seek())
    }
}
fn illegal_seek() -> io::Error {
    io::Error::other("java.io.IOException: Illegal seek")
}

/// A compressed file as `readHeader` opens it, for one pass over the header and the records. A pipe
/// is read to its end. A damaged place fails the whole request of the consumer in which it lies.
pub(super) fn open_compressed(path: &str) -> io::Result<Box<dyn Read>> {
    let file = ParsingUtils::openInputStream(path)?;
    let input = GzipReader::from_read(file, Some(Path::new(path)))?.joined(512_000);
    let stream: Box<dyn Read> = Box::new(input);
    let stream = PositionalBufferedStream::withBufferSize(stream, 512_000)?;
    Ok(Box::new(Input(stream)))
}
fn open(path: &str, header: bool) -> io::Result<Input<'static>> {
    let compressed = AbstractFeatureReader::hasBlockCompressedExtension(path);
    let pipe = ParsingUtils::is_pipe(path);
    if pipe && !header {
        if compressed {
            // HTSJDK waits for ever if the pipe has a name, and fails later if not.
            return Err(illegal_seek());
        }
        // As in HTSJDK. If all was read with the header, there are no records and no
        // error. A named pipe waits here for another writer.
        input_warnings::warn(
            path,
            "is a pipe, and is opened once for the header and once for the records. Records can be missing or cut in the output. Save the data in a regular file and use that.",
        );
    }
    let file = ParsingUtils::openInputStream(path)?;
    let size = if compressed && !header { 1000 } else { 512_000 };
    let name = Some(Path::new(path));
    let stream: Box<dyn Read> = if compressed && pipe {
        let input = BufferedInput::new(ChannelOfPipe(file), BUFFER_SIZE)?;
        Box::new(GzipReader::new(input, name)?)
    } else if compressed {
        Box::new(GzipReader::from_read(file, name)?.joined(size as usize))
    } else {
        Box::new(file)
    };
    PositionalBufferedStream::withBufferSize(stream, size).map(Input)
}

pub struct TribbleIndexedFeatureReader<C: FeatureCodec> {
    path: String,
    codec: C,
    header: FeatureCodecHeader<C::Header>,
    index: Option<Box<dyn Lookup>>,
    need_check: bool,
    seekable: Option<File>,
    stream_closed: bool,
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
            seekable: None,
            stream_closed: false,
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

    // Equivalence: EQH-VCF-AHEAD
    fn scan(
        &mut self,
        start: Option<Start>,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        let mut input = open(&self.path, false)?;
        // Header parsing may initialize a stateful codec. Replaying readHeader
        // here would reset it. Skip only the bytes recorded by the codec.
        input.0.skip(self.header.getHeaderEnd())?;
        Ok(Box::new(TribbleFeatureIterator::whole(
            &self.path,
            &mut self.codec,
            input,
            start,
        )?))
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
        if self.stream_closed {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "Stream Closed"));
        }
        if self.seekable.is_none() {
            self.seekable = Some(ParsingUtils::openInputStream(&self.path)?);
        }
        let file = self.seekable.as_ref().expect("opened above");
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
        self.scan(None)
    }

    // Equivalence: EQH-VCF-AHEAD
    fn streamingIterator(
        &mut self,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        // A gzip refill can itself warn and register a file as already reported.
        // Leave such refills at the ordinary line iterator's exact position.
        if !self.codec.canDecodeAhead()
            || AbstractFeatureReader::hasBlockCompressedExtension(&self.path)
        {
            return self.iterator();
        }
        self.scan(Start::for_file(&self.path))
    }

    fn close(&mut self) -> io::Result<()> {
        if self.seekable.take().is_some() {
            self.stream_closed = true;
        }
        Ok(())
    }
}

struct Query<'a> {
    file: &'a File,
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
            let mut file = self.file;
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
    /// None for a query, which must not use the pool, and for a pipe, which could block.
    start: Option<Start>,
    ahead: Option<Box<dyn RecordsAhead<C::Record>>>,
    buffered: Option<BufferedScan<C, Input<'a>>>,
}

impl<'a, C: FeatureCodec> TribbleFeatureIterator<'a, C> {
    fn whole(
        path: &'a str,
        codec: &'a mut C,
        input: Input<'a>,
        start: Option<Start>,
    ) -> io::Result<Self> {
        let source = Some(codec.makeSourceFromStream(input)?);
        let mut cursor = Self {
            path,
            codec,
            query: None,
            source,
            current: None,
            start,
            ahead: None,
            buffered: None,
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
            start: None,
            ahead: None,
            buffered: None,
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

    // Equivalence: EQH-VCF-AHEAD
    fn readNextRecord(&mut self, previous: Option<&C::Record>) -> io::Result<()> {
        if self.start.is_some() && self.readAhead(previous)? {
            return Ok(());
        }
        while let Some(source) = &mut self.source {
            if !self.codec.isDone(source)? {
                let feature = self.codec.decode(source);
                let feature = feature.map_err(|e| self.failed(e, previous))?;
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

    // Equivalence: EQH-VCF-AHEAD
    /// The next record of a whole scan that goes on ahead. False if it doesn't, or not yet.
    fn readAhead(&mut self, previous: Option<&C::Record>) -> io::Result<bool> {
        let Some(source) = &mut self.source else {
            return Ok(false);
        };
        if self.start.as_mut().is_some_and(Start::is_due) && !self.codec.isDone(source)? {
            self.ahead = self.codec.recordsAhead(true);
            self.buffered = self.codec.bufferedScan();
        }
        if let Some(next) = &mut self.buffered {
            if self.codec.isDone(source)? {
                return Ok(false);
            }
            // Without a record, the ordinary loop decodes it.
            self.current = next(self.codec, source);
            return Ok(self.current.is_some());
        }
        let Some(ahead) = &mut self.ahead else {
            return Ok(false);
        };
        let next = loop {
            match ahead.next(&mut |bytes| source.readMore(bytes), &|e, _| e) {
                // A line without a record
                Ok(Some(None)) => {}
                Ok(next) => break next.flatten(),
                Err(error) => return Err(self.failed(error, previous)),
            }
        };
        self.current = next;
        Ok(true)
    }

    #[cold]
    fn failed(&self, error: io::Error, previous: Option<&C::Record>) -> io::Error {
        AbstractFeatureReader::decodeError(self.path, error, || {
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
        self.ahead = None;
        self.buffered = None;
        self.start = None;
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
