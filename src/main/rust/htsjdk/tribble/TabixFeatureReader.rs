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

//! Read local BGZF features sequentially or through a Tabix index.
//! Header parsing and full traversals each use an independent compressed
//! input. Queries borrow the indexed stream and reuse the original codec.
#![allow(non_snake_case)]

use super::{
    readers::{
        LineReader, PositionalBufferedStream, SynchronousLineReader, TabixIterator,
        TabixReader,
    },
    util::local_path,
    AbstractFeatureReader, AsciiFeatureCodec, CloseableTribbleIterator, EmptyIterator,
    FeatureCodecHeader, FeatureReader,
};
use crate::htsjdk::samtools::util::{
    BlockCompressedInputStream, CloseableIterator, IteratorError, Locatable, RuntimeIOException, TupleElement,
};
use std::{fs::File, io};

pub struct TabixFeatureReader<C: AsciiFeatureCodec> {
    path: String,
    codec: C,
    header: FeatureCodecHeader<C::Header>,
    tabix: TabixReader<'static>,
    names: Vec<String>,
    index_target: Option<String>,
}

impl<C: AsciiFeatureCodec> TabixFeatureReader<C> {
    pub fn new(file: &str, codec: C) -> io::Result<Self> {
        Self::withIndex(file, None, codec)
    }

    pub fn withIndex(file: &str, index: Option<&str>, codec: C) -> io::Result<Self> {
        Self::withWrappers(file, index, codec, None, None)
    }

    /// Local files bypass the custom-provider channel wrappers.
    pub fn withWrappers(
        file: &str,
        index: Option<&str>,
        codec: C,
        wrapper: Option<fn(File) -> File>,
        index_wrapper: Option<fn(File) -> File>,
    ) -> io::Result<Self> {
        Self::withTarget(file, index, codec, wrapper, index_wrapper, None)
    }

    pub(super) fn withTarget(
        file: &str,
        index: Option<&str>,
        mut codec: C,
        wrapper: Option<fn(File) -> File>,
        index_wrapper: Option<fn(File) -> File>,
        target: Option<&str>,
    ) -> io::Result<Self> {
        let path = codec.getPathToDataFile(file).map_err(io::Error::other)?;
        let tabix = if target.is_some() {
            TabixReader::withIndexTarget(&path, index, target)?
        } else {
            TabixReader::withWrappers(&path, index, wrapper, index_wrapper)?
        };
        let names = sequence_names(&tabix);
        let header = Self::readHeader(&path, &mut codec)
            .map_err(|err| AbstractFeatureReader::headerError(&path, err))?;
        Ok(Self {
            path,
            codec,
            header,
            tabix,
            names,
            index_target: target.map(str::to_owned),
        })
    }

    fn open(path: &str) -> io::Result<PositionalBufferedStream<impl io::Read>> {
        Self::open_source(path, false)
    }

    fn open_source(
        path: &str,
        sequential: bool,
    ) -> io::Result<PositionalBufferedStream<impl io::Read>> {
        // The positional text reader refills via Java's bulk read. It can
        // receive a short prefix before an empty BGZF member, then refill
        // again. Indexed queries use the separate TabixReader.
        struct Bulk(BlockCompressedInputStream<'static>);
        impl io::Read for Bulk {
            fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
                self.0.readBuffer(dst).map(|n| n.max(0) as usize)
            }
        }
        let file = local_path(path)?;
        let mut stream = BlockCompressedInputStream::fromFile(&file)?;
        // Only the dedicated full scan owns this handle. Keep header reads
        // and random queries synchronous, and preserve bulk-read boundaries.
        if sequential
            && std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() >= 8 * 1024 * 1024)
        {
            let n = std::thread::available_parallelism().map_or(1, usize::from);
            if n >= 3 {
                stream.start_inflate(if n > 4 { 2 } else { 1 });
            }
        }
        Ok(PositionalBufferedStream::new(Bulk(stream)))
    }

    fn readHeader(path: &str, codec: &mut C) -> io::Result<FeatureCodecHeader<C::Header>> {
        let mut source = codec.makeSourceFromStream(Self::open(path)?)?;
        let result = codec.readHeader(&mut source);
        codec.close(&mut source);
        result
    }
}

fn sequence_names(reader: &TabixReader<'_>) -> Vec<String> {
    // TabixReader uses a HashMap initialized to the number of references.
    // Reconstruct bucket order for ordinary Java string keys and break ties
    // by the original dictionary order, independent of Rust's hash seed.
    let mut names: Vec<_> = reader.getChromosomes().into_iter().collect();
    let mut capacity = names.len().next_power_of_two();
    if names.len() > (capacity * 3) / 4 {
        capacity *= 2;
    }
    names.sort_by_cached_key(|name| {
        let hash = name.javaHashCode() as u32;
        (
            (hash ^ (hash >> 16)) as usize & (capacity - 1),
            reader.chr2tid(name),
        )
    });
    names.into_iter().map(str::to_owned).collect()
}

impl<C: AsciiFeatureCodec> FeatureReader for TabixFeatureReader<C> {
    type Record = C::Record;
    type Header = C::Header;

    fn hasIndex(&mut self) -> io::Result<bool> {
        Ok(true)
    }
    fn getSequenceNames(&mut self) -> io::Result<Vec<&str>> {
        Ok(self.names.iter().map(String::as_str).collect())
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
        if self.index_target.as_deref().is_some_and(|name| name != chr) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput,
                "Tabix reader was opened for a different sequence"));
        }
        let tid = self.tabix.chr2tid(chr);
        if tid < 0 {
            return Ok(Box::new(EmptyIterator::<C::Record>::new()));
        }
        let begin = start.wrapping_sub(1);
        let lines = Input::Indexed(self.tabix.query(tid, begin, end));
        Ok(Box::new(TabixFeatureIterator::new(
            &self.path,
            &mut self.codec,
            lines,
            begin,
            end,
        )?))
    }

    fn iterator(&mut self) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        let source = Self::open_source(&self.path, true)?;
        let lines = Input::Sequential(Box::new(SynchronousLineReader::new(source)));
        Ok(Box::new(TabixFeatureIterator::new(
            &self.path,
            &mut self.codec,
            lines,
            0,
            i32::MAX,
        )?))
    }

    fn close(&mut self) -> io::Result<()> {
        self.tabix.close();
        Ok(())
    }
}

enum Input<'a> {
    Indexed(TabixIterator<'a, 'static>),
    Sequential(Box<dyn LineReader + 'a>),
}

/// The Java inner FeatureIterator eagerly reads the first matching record.
/// The lower bound is exclusive and the upper bound is inclusive.
pub struct TabixFeatureIterator<'a, C: AsciiFeatureCodec> {
    path: &'a str,
    codec: &'a mut C,
    lines: Input<'a>,
    line: String,
    begin: i32,
    end: i32,
    current: Option<C::Record>,
}

impl<'a, C: AsciiFeatureCodec> TabixFeatureIterator<'a, C> {
    fn new(
        path: &'a str,
        codec: &'a mut C,
        lines: Input<'a>,
        begin: i32,
        end: i32,
    ) -> io::Result<Self> {
        let mut cursor = Self {
            path,
            codec,
            lines,
            line: String::new(),
            begin,
            end,
            current: None,
        };
        cursor.readNextRecord()?;
        Ok(cursor)
    }

    fn readNextRecord(&mut self) -> io::Result<()> {
        let line = &mut self.line;
        loop {
            let prefix = match &mut self.lines {
                Input::Indexed(query) => {
                    let next = query.next_indexed_with(std::mem::take(line))
                        .map_err(|e| io::Error::new(e.kind(), RuntimeIOException::withCause(e)))?;
                    let Some((text, prefix)) = next else { break };
                    *line = text;
                    prefix
                }
                Input::Sequential(reader) => {
                    if !reader.read_line_into(line)? {
                        break;
                    }
                    None
                }
            };
            let decoded = match prefix {
                Some(prefix) => self.codec.decodeIndexedBlock(line, prefix),
                None => self.codec.decodeLineBuffer(line),
            };
            let Some(feature) = decoded.map_err(|e| {
                AbstractFeatureReader::decodeError(self.path, e, || {
                    format!("Error parsing line: {line}")
                })
            })?
            else {
                continue;
            };
            if feature.getStart() > self.end {
                break;
            }
            if feature.getEnd() <= self.begin {
                continue;
            }
            self.current = Some(feature);
            break;
        }
        Ok(())
    }
}

impl<C: AsciiFeatureCodec> Iterator for TabixFeatureIterator<'_, C> {
    type Item = io::Result<C::Record>;
    fn next(&mut self) -> Option<Self::Item> {
        let record = self.current.take()?;
        Some(match self.readNextRecord() {
            Ok(()) => Ok(record),
            Err(e) => Err(AbstractFeatureReader::nextError(&record, e)),
        })
    }
}
impl<C: AsciiFeatureCodec> CloseableIterator for TabixFeatureIterator<'_, C> {
    fn hasNext(&mut self) -> bool {
        self.current.is_some()
    }
    fn close(&mut self) {
        // Indexed queries borrow the stream owned by TabixReader.
        if let Input::Sequential(reader) = &mut self.lines {
            reader.close();
        }
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Remove is not supported in Iterators",
        )))
    }
}
