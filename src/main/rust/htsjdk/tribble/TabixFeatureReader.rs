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
    lines_ahead::{RecordsAhead, Start},
    readers::{
        LineReader, PositionalBufferedStream, SynchronousLineReader, TabixIteratorLineReader,
        TabixReader,
    },
    util::local_path,
    AbstractFeatureReader, AsciiFeatureCodec, CloseableTribbleIterator, EmptyIterator,
    FeatureCodecHeader, FeatureReader,
};
use crate::htsjdk::samtools::util::{
    BlockCompressedInputStream, CloseableIterator, IteratorError, Locatable,
};
use java_behavior::hash_map::JavaHashSet;
use std::{
    fs::File,
    io::{self, Read},
};

/// The stream of a header or a whole scan. It fills a request over several members. If a later
/// one is damaged, all of the request fails, and the reader of lines gets no part of it.
struct Input(PositionalBufferedStream<BlockCompressedInputStream<'static>>);

impl Read for Input {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let len = dst.len().min(i32::MAX as usize);
        Ok(self.0.readRange(dst, 0, len)?.max(0) as usize)
    }
}

pub struct TabixFeatureReader<C: AsciiFeatureCodec> {
    path: String,
    codec: C,
    header: FeatureCodecHeader<C::Header>,
    tabix: TabixReader<'static>,
    names: Vec<String>,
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
        mut codec: C,
        wrapper: Option<fn(File) -> File>,
        index_wrapper: Option<fn(File) -> File>,
    ) -> io::Result<Self> {
        let path = codec.getPathToDataFile(file).map_err(io::Error::other)?;
        let tabix = TabixReader::withWrappers(&path, index, wrapper, index_wrapper)?;
        let names = sequence_names(&tabix);
        let header = Self::readHeader(&path, &mut codec)
            .map_err(|err| AbstractFeatureReader::headerError(&path, err))?;
        Ok(Self {
            path,
            codec,
            header,
            tabix,
            names,
        })
    }

    fn open(path: &str, scan: bool) -> io::Result<Input> {
        let blocks = BlockCompressedInputStream::fromFile(local_path(path)?)?;
        let mut blocks = blocks.forLines().failingWhole();
        if scan {
            blocks.start_inflate();
        }
        Ok(Input(PositionalBufferedStream::new(blocks)))
    }

    // Equivalence: EQH-VCF-AHEAD
    fn scan(
        &mut self,
        start: Option<Start>,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        let lines = SynchronousLineReader::new(Self::open(&self.path, start.is_some())?);
        Ok(Box::new(TabixFeatureIterator::new(
            &self.path,
            &mut self.codec,
            lines,
            0,
            i32::MAX,
            start,
        )?))
    }

    fn readHeader(path: &str, codec: &mut C) -> io::Result<FeatureCodecHeader<C::Header>> {
        let mut source = codec.makeSourceFromStream(Self::open(path, false)?)?;
        let result = codec.readHeader(&mut source);
        codec.close(&mut source);
        result
    }
}

/// The names in the order of `TabixReader.mChr2tid`, a `new HashMap<>(n)` for `n` sequences.
fn sequence_names(reader: &TabixReader<'_>) -> Vec<String> {
    let mut names: Vec<_> = reader.getChromosomes().into_iter().collect();
    names.sort_by_cached_key(|name| reader.chr2tid(name));
    let capacity = names.len() as i32;
    let mut order = JavaHashSet::with_initial_capacity(capacity).expect("not negative");
    for name in names {
        order.add(name);
    }
    order.into_iter().map(str::to_owned).collect()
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
        let tid = self.tabix.chr2tid(chr);
        if tid < 0 {
            return Ok(Box::new(EmptyIterator::<C::Record>::new()));
        }
        let begin = start.wrapping_sub(1);
        let lines = TabixIteratorLineReader::new(self.tabix.query(tid, begin, end));
        Ok(Box::new(TabixFeatureIterator::new(
            &self.path,
            &mut self.codec,
            lines,
            begin,
            end,
            None,
        )?))
    }

    fn iterator(&mut self) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        self.scan(None)
    }

    // Equivalence: EQH-VCF-AHEAD
    fn streamingIterator(
        &mut self,
    ) -> io::Result<Box<dyn CloseableTribbleIterator<C::Record> + '_>> {
        if !self.codec.canDecodeAhead() {
            return self.iterator();
        }
        self.scan(Start::for_file(&self.path))
    }

    fn close(&mut self) -> io::Result<()> {
        self.tabix.close();
        Ok(())
    }
}

/// The Java inner FeatureIterator eagerly reads the first matching record.
/// The lower bound is exclusive and the upper bound is inclusive.
pub struct TabixFeatureIterator<'a, C: AsciiFeatureCodec> {
    path: &'a str,
    codec: &'a mut C,
    lines: Box<dyn LineReader + 'a>,
    begin: i32,
    end: i32,
    current: Option<C::Record>,
    /// None for a query, which must not use the pool.
    start: Option<Start>,
    ahead: Option<Box<dyn RecordsAhead<C::Record>>>,
}

impl<'a, C: AsciiFeatureCodec> TabixFeatureIterator<'a, C> {
    fn new(
        path: &'a str,
        codec: &'a mut C,
        lines: impl LineReader + 'a,
        begin: i32,
        end: i32,
        start: Option<Start>,
    ) -> io::Result<Self> {
        let mut cursor = Self {
            path,
            codec,
            lines: Box::new(lines),
            begin,
            end,
            current: None,
            start,
            ahead: None,
        };
        cursor.readNextRecord()?;
        Ok(cursor)
    }

    // Equivalence: EQH-VCF-AHEAD
    fn readNextRecord(&mut self) -> io::Result<()> {
        if self.start.is_some() && self.readAhead()? {
            return Ok(());
        }
        while let Some(mut line) = self.lines.readLine()? {
            let feature = self.codec.decodeLineBuffer(&mut line);
            let Some(feature) = feature.map_err(|e| Self::failed(self.path, e, &line))? else {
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

    // Equivalence: EQH-VCF-AHEAD
    /// The next record of a whole scan that goes on ahead. False if it doesn't, or not yet.
    fn readAhead(&mut self) -> io::Result<bool> {
        if self.start.as_mut().is_some_and(Start::is_due) {
            self.ahead = self.codec.recordsAhead(false);
        }
        let Some(ahead) = &mut self.ahead else {
            return Ok(false);
        };
        let failed = |e, line: &str| Self::failed(self.path, e, line);
        loop {
            match ahead.next(&mut |bytes| self.lines.readMore(bytes), &failed)? {
                // A line without a record
                Some(None) => {}
                Some(Some(feature)) if feature.getEnd() <= self.begin => {}
                next => {
                    self.current = next.flatten();
                    return Ok(true);
                }
            }
        }
    }

    #[cold]
    fn failed(path: &str, error: io::Error, line: &str) -> io::Error {
        AbstractFeatureReader::decodeError(path, error, || format!("Error parsing line: {line}"))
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
        self.ahead = None;
        self.start = None;
        self.lines.close();
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Remove is not supported in Iterators",
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::{
        samtools::util::BlockCompressedOutputStream,
        tribble::{
            bed::BEDCodec,
            index::{Index, IndexFactory},
        },
    };
    use std::{fs, io::Write};

    fn compress(text: &str) -> Vec<u8> {
        let mut packed = Vec::new();
        let mut out = BlockCompressedOutputStream::new(&mut packed, None).unwrap();
        out.write_all(text.as_bytes()).unwrap();
        out.close().unwrap();
        drop(out);
        packed
    }

    // The empty member ends the first read, which has complete lines. The reader of lines asks
    // for more than those, and HTSJDK then gives it nothing.
    #[test]
    fn lines_before_a_cut_member_are_lost_with_the_request() {
        let path = std::env::temp_dir().join(format!("tabix-scan-{}.bed.gz", std::process::id()));
        let index_path = path.with_extension("gz.tbi");
        let mut packed = compress("c1\t10\t20\ta\nc1\t30\t40\tb\n");
        let first = packed.len();
        packed.extend(compress("c1\t50\t60\tc\n"));
        fs::write(&path, &packed).unwrap();
        let index = IndexFactory::createTabixIndex(&path, &mut BEDCodec::new(), None).unwrap();
        index.writeBasedOnFeaturePath(&path).unwrap();
        let open = || TabixFeatureReader::new(path.to_str().unwrap(), BEDCodec::new());
        let scanned = open().unwrap().iterator().unwrap().count();
        fs::write(&path, &packed[..first + 30]).unwrap();
        let error = open().err().map(|e| e.to_string()).unwrap_or_default();
        fs::remove_file(index_path).unwrap();
        fs::remove_file(path).unwrap();
        assert_eq!(scanned, 3);
        assert!(
            error.contains("Unable to parse header with error: Premature end of file"),
            "{error}"
        );
    }
}
