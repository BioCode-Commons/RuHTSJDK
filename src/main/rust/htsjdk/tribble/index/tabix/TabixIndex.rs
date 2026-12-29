/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! Tabix TBI v1. Stream constructors and write operate on the little-endian
//! payload. File constructors and writePath handle the BGZF wrapper.
#![allow(non_snake_case)]

use super::TabixFormat;
use crate::htsjdk::{
    samtools::{
        util::{
            file_uri, BlockCompressedInputStream, BlockCompressedOutputStream, StringUtil,
            TupleElement,
        },
        Bin, BinningIndexContent, BinningIndexContentBinList, Chunk, GenomicIndexUtil, LinearIndex,
    },
    tribble::{
        index::{Block, Index},
        util::{LittleEndianInputStream, LittleEndianOutputStream},
        Tribble, TribbleException,
    },
};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct TabixIndex {
    format: TabixFormat,
    names: Vec<String>,
    indices: Vec<Option<BinningIndexContent>>,
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, TribbleException::new(msg))
}
fn argument(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.into())
}
fn length(n: i32) -> io::Result<usize> {
    usize::try_from(n).map_err(|_| invalid(n.to_string()))
}

impl TabixIndex {
    pub const MAGIC_NUMBER: i32 = i32::from_le_bytes(*b"TBI\x01");

    pub fn new(
        format: TabixFormat,
        names: Vec<String>,
        indices: Vec<Option<BinningIndexContent>>,
    ) -> io::Result<Self> {
        if names.len() != indices.len() {
            return Err(argument("sequenceNames.size() != indices.length"));
        }
        Ok(Self {
            format,
            names,
            indices,
        })
    }
    pub fn fromFile(file: impl AsRef<Path>) -> io::Result<Self> {
        let mut input = BlockCompressedInputStream::fromFile(file)?;
        let result = Self::read_index(&mut input, true);
        input.close()?;
        result
    }
    pub fn fromPath(path: impl AsRef<Path>) -> io::Result<Self> {
        let mut input = BlockCompressedInputStream::new(File::open(path)?);
        let result = Self::read_index(&mut input, true);
        input.close()?;
        result
    }
    /// Pass a borrowed decompressed reader to keep the stream available.
    /// The optional trailing unmapped-count field is left unread.
    pub fn fromInputStream(source: impl Read) -> io::Result<Self> {
        Self::read_index(source, false)
    }

    pub(in crate::htsjdk::tribble::index) fn read_index(
        source: impl Read,
        buffered: bool,
    ) -> io::Result<Self> {
        let mut input = LittleEndianInputStream::new(source);
        if input.readInt()? != Self::MAGIC_NUMBER {
            // Upstream reports the expected magic number.
            return Err(invalid(format!(
                "Unexpected magic number 0x{:x}",
                Self::MAGIC_NUMBER
            )));
        }
        let n = length(input.readInt()?)?;
        let format = TabixFormat::withColumns(
            input.readInt()?,
            input.readInt()?,
            input.readInt()?,
            input.readInt()?,
            input.readInt()? as u16,
            input.readInt()?,
        );
        let size = length(input.readInt()?)?;
        let block = if buffered {
            // The file and factory constructors supply a buffered stream.
            // Fill across internal boundaries without trusting the declared
            // size for an up-front allocation.
            let mut bytes = Vec::new();
            (&mut input).take(size as u64).read_to_end(&mut bytes)?;
            bytes
        } else {
            // Java calls read(nameBlock) once, even for an empty name table.
            // A short read leaves the remaining bytes on the caller's stream.
            let mut bytes = vec![0; size];
            let count = input.readBuffer(&mut bytes)?;
            bytes.truncate(count.max(0) as usize);
            bytes
        };
        if block.len() != size {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Premature end of file reading Tabix header",
            ));
        }
        let mut names = Vec::new();
        let mut start = 0;
        for _ in 0..n {
            let offset = block[start..]
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| invalid(format!("Index {size} out of bounds for length {size}")))?;
            names.push(StringUtil::bytesToString(&block[start..start + offset]));
            start += offset + 1;
        }
        if start != size {
            return Err(invalid(
                "Tabix header format exception.  Sequence name block is longer than expected",
            ));
        }
        let mut indices = Vec::new();
        for reference in 0..n {
            indices.push(Self::read_sequence(reference as i32, &mut input)?);
        }
        Self::new(format, names, indices)
    }

    fn read_sequence<R: Read>(
        reference: i32,
        input: &mut LittleEndianInputStream<R>,
    ) -> io::Result<Option<BinningIndexContent>> {
        let count = input.readInt()?;
        // In HTSJDK a null sequence consumes one integer and no linear index.
        if count == 0 {
            return Ok(None);
        }
        let mut bins: Vec<Option<Box<Bin>>> = Vec::new();
        let mut extra = std::collections::BTreeMap::new();
        for _ in 0..count {
            let number = input.readInt()?;
            let chunks_count = input.readInt()?;
            if chunks_count < 0 {
                return Err(invalid(format!("Illegal Capacity: {chunks_count}")));
            }
            let mut chunks = Vec::new();
            for _ in 0..chunks_count {
                chunks.push(Chunk::new(input.readLong()?, input.readLong()?));
            }
            if number < 0 {
                return Err(invalid(format!(
                    "Index {number} out of bounds for length {}",
                    extra
                        .last_key_value()
                        .map_or(bins.len(), |(&key, _)| key as usize + 1)
                )));
            }
            let mut bin = Box::new(Bin::new(reference, number));
            bin.setChunkList(Some(chunks));
            // Java retains bins outside the usual hierarchy, including the
            // duplicate check, even though a region query cannot select them.
            let prev = if number > GenomicIndexUtil::MAX_BINS {
                extra.insert(number, bin)
            } else {
                let slot = number as usize;
                if slot >= bins.len() {
                    bins.resize_with(slot + 1, || None);
                }
                bins[slot].replace(bin)
            };
            if prev.is_some() {
                return Err(invalid(format!(
                    "Bin {number} appears more than once in file"
                )));
            }
        }
        let mut entries = Vec::new();
        for _ in 0..length(input.readInt()?)? {
            entries.push(input.readLong()?);
        }
        Ok(Some(BinningIndexContent::new(
            reference,
            BinningIndexContentBinList::from_tabix(bins, extra, count.max(0)),
            LinearIndex::new(reference, 0, entries),
        )))
    }
    pub fn getFormatSpec(&self) -> &TabixFormat {
        &self.format
    }
    pub fn getFormatSpecMut(&mut self) -> &mut TabixFormat {
        &mut self.format
    }
    pub fn getIndices(&self) -> &[Option<BinningIndexContent>] {
        &self.indices
    }
    pub fn getIndicesMut(&mut self) -> &mut [Option<BinningIndexContent>] {
        &mut self.indices
    }

    /// The Tabix implementation returns null. A caller using the generic
    /// Index trait sees an empty slice because that trait cannot return null.
    pub fn getProperties(&self) -> Option<&[(String, String)]> {
        None
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        Some(self) == other.into()
    }
    pub fn hashCode(&self) -> i32 {
        let next = |h: i32, v: i32| h.wrapping_mul(31).wrapping_add(v);
        let names = self
            .names
            .iter()
            .fold(1, |h, name| next(h, name.javaHashCode()));
        let indices = self.indices.iter().fold(1, |h, index| {
            next(h, index.as_ref().map_or(0, BinningIndexContent::hashCode))
        });
        next(next(self.format.hashCode(), names), indices)
    }

    /// The destination receives a complete BGZF stream including its EOF marker.
    pub fn writeCompressed(&self, output: impl Write) -> io::Result<()> {
        let mut compressed = BlockCompressedOutputStream::new(output, None)?;
        let result = self.write(&mut LittleEndianOutputStream::new(&mut compressed));
        let closed = compressed.close();
        result.and(closed)
    }
}

impl Index for TabixIndex {
    fn getBlocks(&self, chr: &str, start: i32, end: i32) -> io::Result<Vec<Block>> {
        let index = self
            .names
            .iter()
            .position(|s| s == chr)
            .and_then(|id| self.indices[id].as_ref());
        let Some(index) = index else {
            return Ok(Vec::new());
        };
        let chunks = index
            .getChunksOverlapping(start, end)
            .map_err(argument)?
            .unwrap_or_default();
        Ok(chunks
            .into_iter()
            .map(|chunk| {
                let offset = chunk.getChunkStart();
                Block::new(offset, chunk.getChunkEnd().wrapping_sub(offset))
            })
            .collect())
    }
    fn isCurrentVersion(&self) -> bool {
        true
    }
    fn getSequenceNames(&self) -> Vec<&str> {
        self.names.iter().map(String::as_str).collect()
    }
    fn containsChromosome(&self, chr: &str) -> bool {
        self.names.iter().any(|s| s == chr)
    }
    fn getProperties(&self) -> &[(String, String)] {
        &[]
    }
    fn equalsIgnoreProperties(&self, other: &Self) -> bool {
        self == other
    }
    fn writePath(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.writeCompressed(File::create(path)?)
    }
    fn writeBasedOnFeaturePath(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        if !path.is_file() {
            let mut uri = file_uri(path)?;
            if path.is_dir() && !uri.ends_with('/') {
                uri.push('/');
            }
            return Err(io::Error::other(format!(
                "Cannot write based on a non-regular file: {uri}"
            )));
        }
        self.writePath(Tribble::tabixIndexPath(path)?)
    }

    fn write<W: Write>(&self, output: &mut LittleEndianOutputStream<W>) -> io::Result<()> {
        let spec = self.format;
        let size = self.names.iter().fold(self.names.len() as i32, |n, s| {
            n.wrapping_add(s.encode_utf16().count() as i32)
        });
        for n in [
            Self::MAGIC_NUMBER,
            self.names.len() as i32,
            spec.flags,
            spec.sequenceColumn,
            spec.startPositionColumn,
            spec.endPositionColumn,
            i32::from(spec.metaCharacter),
            spec.numHeaderLinesToSkip,
            size,
        ] {
            output.writeInt(n)?;
        }
        for name in &self.names {
            output.writeBuffer(&StringUtil::stringToBytes(name))?;
            output.write(0)?;
        }
        for index in &self.indices {
            let Some(index) = index else {
                output.writeInt(0)?;
                continue;
            };
            let bins = index.getBins();
            output.writeInt(bins.numberOfNonNullBins)?;
            for bin in bins {
                output.writeInt(bin.getBinNumber())?;
                let chunks = bin.getChunkList();
                output.writeInt(chunks.len() as i32)?;
                for chunk in chunks {
                    output.writeLong(chunk.getChunkStart())?;
                    output.writeLong(chunk.getChunkEnd())?;
                }
            }
            let linear = index.getLinearIndex();
            if linear.getIndexStart() != 0 {
                return Err(argument("Non-zero linear index start"));
            }
            output.writeInt(linear.size())?;
            for &entry in linear.getIndexEntries() {
                output.writeLong(entry)?;
            }
        }
        Ok(())
    }
}
