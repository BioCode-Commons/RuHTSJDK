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

//! Shared BAI parsing and bin arithmetic. Only the requested reference's
//! bins and the relevant portion of its linear index are materialized.
#![allow(non_snake_case)]

use super::{
    seekablestream::SeekableStream, BAMFileConstants, BAMIndexContent, BAMIndexError as Error,
    BAMIndexMetaData, Bin, BinningIndexContentBinList, CandidateBins, Chunk,
    GenomicIndexUtil as Genomic, IndexFileBuffer, IndexStreamBuffer, LinearIndex,
    MemoryMappedFileBuffer, RandomAccessFileBuffer, SAMException, SAMSequenceDictionary,
};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    path::Path,
};

type Result<T> = std::result::Result<T, Error>;

struct DecodedQuery<B> {
    bins: B,
    count: i32,
    stats: BAMIndexMetaData,
    linear: LinearIndex,
}

pub struct AbstractBAMFileIndex<'a> {
    buffer: Box<dyn IndexFileBuffer + 'a>,
    dictionary: Option<SAMSequenceDictionary>,
    references: i32,
    // Cache only discovered addresses. An untrusted sequence count must not
    // cause an allocation proportional to a potentially corrupt length.
    offsets: HashMap<i32, i64>,
    #[cfg(unix)]
    metadata_scan: std::sync::Weak<()>,
}

impl<'a> AbstractBAMFileIndex<'a> {
    pub fn new(path: impl AsRef<Path>, dictionary: Option<&SAMSequenceDictionary>) -> Result<Self> {
        Self::withMemoryMapping(path, dictionary, true)
    }
    pub fn withMemoryMapping(
        path: impl AsRef<Path>,
        dictionary: Option<&SAMSequenceDictionary>,
        useMemoryMapping: bool,
    ) -> Result<Self> {
        let path = path.as_ref();
        #[cfg(unix)]
        let mut metadata_scan = std::sync::Weak::new();
        let buffer: Box<dyn IndexFileBuffer> = if useMemoryMapping {
            let buffer = MemoryMappedFileBuffer::new(path)?;
            #[cfg(unix)]
            {
                metadata_scan = std::sync::Arc::downgrade(&buffer.metadata_scan);
            }
            Box::new(buffer)
        } else {
            Box::new(RandomAccessFileBuffer::new(path)?)
        };
        let index = Self::fromBuffer(
            buffer,
            path.file_name().and_then(|s| s.to_str()),
            dictionary,
        )?;
        #[cfg(unix)]
        let index = Self {
            metadata_scan,
            ..index
        };
        Ok(index)
    }
    pub fn fromSeekable(
        stream: impl SeekableStream + 'a,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        let source = stream.getSource().map(str::to_owned);
        Self::fromBuffer(
            Box::new(IndexStreamBuffer::new(stream)),
            source.as_deref(),
            dictionary,
        )
    }
    pub fn fromBuffer(
        buffer: Box<dyn IndexFileBuffer + 'a>,
        source: Option<&str>,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Self> {
        let mut index = Self {
            buffer,
            dictionary: dictionary.cloned(),
            references: 0,
            offsets: HashMap::new(),
            #[cfg(unix)]
            metadata_scan: std::sync::Weak::new(),
        };
        index.verifyIndexMagicNumber(source)?;
        index.initParameters()?;
        Ok(index)
    }
    pub fn close(&mut self) -> Result<()> {
        Ok(self.buffer.close()?)
    }
    pub const fn getNumIndexLevels() -> i32 {
        Genomic::LEVEL_STARTS.len() as i32
    }
    pub fn getFirstBinInLevel(level: i32) -> Result<i32> {
        if level >= Self::getNumIndexLevels() {
            return Err(SAMException::withMessage(format!(
                "Level number ({level}) is greater than or equal to maximum ({}).",
                Self::getNumIndexLevels()
            ))
            .into());
        }
        Genomic::LEVEL_STARTS
            .get(level as usize)
            .copied()
            .ok_or_else(|| {
                Error::Index(format!(
                    "Index {level} out of bounds for length {}",
                    Self::getNumIndexLevels()
                ))
            })
    }
    pub(super) fn levelSize(level: i32) -> Result<i32> {
        let first = Self::getFirstBinInLevel(level)?;
        let next = if level + 1 == Self::getNumIndexLevels() {
            Genomic::MAX_BINS - 1
        } else {
            Self::getFirstBinInLevel(level + 1)?
        };
        Ok(next - first)
    }
    pub fn getLevelSize(&self, level: i32) -> Result<i32> {
        Self::levelSize(level)
    }
    pub(super) fn binLevel(bin: &Bin) -> Result<i32> {
        let number = bin.getBinNumber();
        if number >= Genomic::MAX_BINS {
            return Err(SAMException::withMessage("Tried to get level for invalid bin.").into());
        }
        Genomic::LEVEL_STARTS
            .iter()
            .rposition(|&start| number >= start)
            .map(|i| i as i32)
            .ok_or_else(|| {
                SAMException::withMessage(format!("Unable to find correct bin for bin {number}"))
                    .into()
            })
    }
    pub fn getLevelForBin(&self, bin: &Bin) -> Result<i32> {
        Self::binLevel(bin)
    }
    pub(super) fn binBounds(bin: &Bin) -> Result<(i32, i32)> {
        let level = Self::binLevel(bin)?;
        let rank = bin.getBinNumber() - Self::getFirstBinInLevel(level)?;
        let width = Genomic::BIN_GENOMIC_SPAN / Self::levelSize(level)?;
        Ok((rank * width + 1, (rank + 1) * width))
    }
    pub fn getFirstLocusInBin(&self, bin: &Bin) -> Result<i32> {
        Ok(Self::binBounds(bin)?.0)
    }
    pub fn getLastLocusInBin(&self, bin: &Bin) -> Result<i32> {
        Ok(Self::binBounds(bin)?.1)
    }
    pub fn getNumberOfReferences(&mut self) -> Result<i32> {
        self.seek(4)?;
        self.readInteger()
    }
    pub fn getStartOfLastLinearBin(&mut self) -> Result<i64> {
        let count = self.getNumberOfReferences()?;
        let mut last = -1;
        for _ in 0..count {
            self.skipBins(false)?;
            let linear = self.readInteger()?;
            if linear > 0 {
                self.skipItems(linear - 1, 8)?;
                last = self.readLong()?;
            }
        }
        Ok(last)
    }
    pub fn getMetaData(&mut self, reference: i32) -> Result<Option<BAMIndexMetaData>> {
        #[cfg(unix)]
        let _scan = self.metadata_scan.upgrade();
        if reference >= self.getNumberOfReferences()? {
            return Ok(None);
        }
        self.skipToSequence(reference)?;
        let count = self.readInteger()?;
        let mut chunks = Vec::new();
        for _ in 0..count {
            let number = self.readInteger()?;
            let n = self.readInteger()?;
            if number == Genomic::MAX_BINS {
                self.readChunks(n, &mut chunks)?;
            } else {
                self.skipItems(n, 16)?;
            }
        }
        Ok(Some(BAMIndexMetaData::fromChunks(Some(&chunks))?))
    }
    /// Older BAI files can end immediately after the last linear index.
    pub fn getNoCoordinateCount(&mut self) -> Result<Option<i64>> {
        #[cfg(unix)]
        let _scan = self.metadata_scan.upgrade();
        let count = self.getNumberOfReferences()?;
        self.skipToSequence(count)?;
        Ok(self.readLong().ok())
    }
    pub fn query(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<BAMIndexContent>> {
        let Some(result) = self.read_query(
            reference,
            start,
            end,
            |capacity| vec![None; capacity],
            |bins, number, chunks| {
                let mut bin = Bin::new(reference, number);
                bin.setChunkList(Some(chunks));
                bins[number as usize] = Some(Box::new(bin));
            },
        )?
        else {
            return Ok(None);
        };
        let bins = BinningIndexContentBinList::from_sparse(result.bins, result.count);
        Ok(Some(BAMIndexContent::new(
            reference,
            bins,
            result.stats,
            result.linear,
        )))
    }

    // Disk queries immediately discard the bins after collecting their chunks.
    // Retain only populated lists, with array order and last-write semantics
    // for repeated bin numbers. Full and cached queries still expose all bins.
    pub(super) fn query_for_span(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
    ) -> Result<Option<(Vec<Chunk>, LinearIndex)>> {
        let Some(result) = self.read_query(
            reference,
            start,
            end,
            |_| BTreeMap::new(),
            |bins, number, chunks| {
                if chunks.is_empty() {
                    bins.remove(&number);
                } else {
                    bins.insert(number, chunks);
                }
            },
        )?
        else {
            return Ok(None);
        };
        let mut lists = result.bins.into_values();
        let mut chunks = lists.next().unwrap_or_default();
        for mut list in lists {
            chunks.append(&mut list);
        }
        Ok(Some((chunks, result.linear)))
    }

    fn read_query<B>(
        &mut self,
        reference: i32,
        start: i32,
        end: i32,
        init: impl FnOnce(usize) -> B,
        mut insert: impl FnMut(&mut B, i32, Vec<Chunk>),
    ) -> Result<Option<DecodedQuery<B>>> {
        if reference >= self.getNumberOfReferences()? {
            return Ok(None);
        }
        let Some(region) = Genomic::regionToBins(start, end) else {
            return Ok(None);
        };
        self.skipToSequence(reference)?;
        let count = self.readInteger()?;
        let mut meta_seen = false;
        let mut meta = Vec::new();
        let max = self.getMaxBinNumberForReference(reference);
        let capacity = max
            .checked_add(1)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| Error::NegativeArraySize(max.wrapping_add(1)))?;
        let mut bins = init(capacity);
        for _ in 0..count {
            let number = self.readInteger()?;
            let n = self.readInteger()?;
            let mut chunks = Vec::new();
            if region.get(number).map_err(Error::BitIndex)? {
                if n < 0 {
                    return Err(Error::IllegalArgument(format!("Illegal Capacity: {n}")));
                }
                self.readChunks(n, &mut chunks)?;
            } else if number == Genomic::MAX_BINS {
                self.readChunks(n, &mut meta)?;
                meta_seen = true;
                continue;
            } else {
                self.skipItems(n, 16)?;
            }
            if number as usize >= capacity {
                return Err(Error::Index(format!(
                    "Index {number} out of bounds for length {capacity}"
                )));
            }
            insert(&mut bins, number, chunks);
        }
        let n = self.readInteger()?;
        let first = LinearIndex::convertToLinearIndexOffset(start);
        let last = if end > 0 {
            LinearIndex::convertToLinearIndexOffset(end).min(n.wrapping_sub(1))
        } else {
            n.wrapping_sub(1)
        };
        let mut entries = Vec::new();
        if first < n {
            let length = last - first + 1;
            if length < 0 {
                return Err(Error::NegativeArraySize(length));
            }
            self.skipItems(first, 8)?;
            entries.reserve((length as usize).min(4096));
            for _ in first..=last {
                entries.push(self.readLong()?);
            }
        }
        let linear = LinearIndex::new(reference, first, entries);
        let stats = BAMIndexMetaData::fromChunks(Some(&meta))?;
        Ok(Some(DecodedQuery {
            bins,
            count: count.wrapping_sub(i32::from(meta_seen)),
            stats,
            linear,
        }))
    }
    fn getMaxBinNumberForReference(&self, reference: i32) -> i32 {
        self.dictionary
            .as_ref()
            .and_then(|d| d.getSequenceByIndex(reference))
            .map_or(Genomic::MAX_BINS, |s| {
                Self::getMaxBinNumberForSequenceLength(s.getSequenceLength())
            })
    }
    pub(crate) fn getMaxBinNumberForSequenceLength(length: i32) -> i32 {
        Genomic::LEVEL_STARTS[Genomic::LEVEL_STARTS.len() - 1] + (length >> 14)
    }
    pub fn getMaxAddressibleGenomicLocation(&self) -> i32 {
        Genomic::BIN_GENOMIC_SPAN
    }
    #[deprecated(note = "Use GenomicIndexUtil::regionToBins")]
    pub fn regionToBins(&self, start: i32, end: i32) -> Option<CandidateBins> {
        Genomic::regionToBins(start, end)
    }
    #[deprecated(note = "Use Chunk::optimizeChunkList")]
    pub fn optimizeChunkList(&self, chunks: &mut [Chunk], minimumOffset: i64) -> Vec<Chunk> {
        Chunk::optimizeChunkList(chunks, minimumOffset)
    }

    pub fn verifyIndexMagicNumber(&mut self, source: Option<&str>) -> Result<()> {
        self.seek(0)?;
        let mut magic = [0; 4];
        self.readBytes(&mut magic)?;
        if magic != BAMFileConstants::BAI_INDEX_MAGIC {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Invalid file header in BAM index {}: {}",
                    source.unwrap_or("null"),
                    String::from_utf8_lossy(&magic)
                ),
            )
            .into());
        }
        Ok(())
    }
    pub fn initParameters(&mut self) -> Result<()> {
        let references = self.getNumberOfReferences()?;
        self.setSequenceIndexes(references)
    }
    pub fn readChunks(&mut self, count: i32, chunks: &mut Vec<Chunk>) -> Result<()> {
        for _ in 0..count {
            let start = self.readLong()?;
            let end = self.readLong()?;
            chunks.push(Chunk::new(start, end));
        }
        Ok(())
    }
    fn skipItems(&mut self, count: i32, width: i32) -> Result<()> {
        let total = count
            .checked_mul(width)
            .filter(|n| *n >= 0)
            .ok_or_else(|| {
                Error::IllegalArgument(format!("Invalid BAM index entry count: {count}"))
            })?;
        self.skipBytes(total)
    }
    fn skipBins(&mut self, read_bin_number: bool) -> Result<()> {
        let count = self.readInteger()?;
        for _ in 0..count {
            // skipToSequence reads the bin number. getStartOfLastLinearBin
            // skips it. Truncated buffers can fail differently on each path.
            if read_bin_number {
                self.readInteger()?;
            } else {
                self.skipBytes(4)?;
            }
            let n = self.readInteger()?;
            self.skipItems(n, 16)?;
        }
        Ok(())
    }
    pub fn skipToSequence(&mut self, index: i32) -> Result<()> {
        if index < 0 || index > self.references {
            return Err(Error::Index(format!(
                "Index {index} out of bounds for length {}",
                self.references.wrapping_add(1)
            )));
        }
        if let Some(&offset) = self.offsets.get(&index) {
            return self.seek(offset);
        }
        let previous = index - 1;
        let first = if let Some(&offset) = self.offsets.get(&previous) {
            self.seek(offset)?;
            previous
        } else {
            self.seek(8)?;
            0
        };
        for _ in first..index {
            self.skipBins(true)?;
            let n = self.readInteger()?;
            self.skipItems(n, 8)?;
        }
        let pos = self.position()?;
        self.offsets.insert(index, pos);
        Ok(())
    }
    pub fn readBytes(&mut self, data: &mut [u8]) -> Result<()> {
        Ok(self.buffer.readBytes(data)?)
    }
    pub fn readInteger(&mut self) -> Result<i32> {
        Ok(self.buffer.readInteger()?)
    }
    pub fn readLong(&mut self) -> Result<i64> {
        Ok(self.buffer.readLong()?)
    }
    pub fn skipBytes(&mut self, count: i32) -> Result<()> {
        Ok(self.buffer.skipBytes(count)?)
    }
    pub fn seek(&mut self, pos: i64) -> Result<()> {
        Ok(self.buffer.seek(pos)?)
    }
    pub fn position(&self) -> Result<i64> {
        Ok(self.buffer.position()?)
    }
    pub fn getBamDictionary(&self) -> Option<&SAMSequenceDictionary> {
        self.dictionary.as_ref()
    }
    pub fn setSequenceIndexes(&mut self, references: i32) -> Result<()> {
        let length = references.wrapping_add(1);
        if length < 0 {
            return Err(Error::NegativeArraySize(length));
        }
        self.references = references;
        self.offsets.clear();
        Ok(())
    }
}
