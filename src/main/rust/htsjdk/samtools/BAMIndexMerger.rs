/*
 * The MIT License
 *
 * Copyright (c) 2018 The Broad Institute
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

//! Merge the indexes of consecutive, coordinate-sorted BAM partitions.
//!
//! The output BAM consists of a separately encoded header, headerless
//! partitions without BGZF terminators and an optional final terminator.
//! Part lengths and the header length are compressed byte counts. The
//! merger retains the input handles but reads only one reference at a time.
#![allow(non_snake_case)]

use super::{
    seekablestream::SeekableStream, util::BlockCompressedFilePointerUtil as Pointer, BAMIndex,
    BAMIndexContent, BAMIndexError, BAMIndexMetaData, Bin, BinaryBAMIndexWriter,
    BinningIndexContentBinList as BinList, CSIIndex, CachingBAMFileIndex,
    CachingBamFileIndexOptimizedForMerging as Optimized, Chunk, DiskBasedBAMFileIndex, IndexMerger,
    LinearIndex, SAMSequenceDictionary,
};
use std::{
    cell::RefCell,
    io::{self, Write},
    rc::Rc,
};

type IndexResult<T> = std::result::Result<T, BAMIndexError>;

/// Operations used by the merger on HTSJDK file-backed index subtypes.
/// Sharing a handle lets the caller close it after finish, as in HTSJDK.
pub trait BAMIndexMergeSource: BAMIndex {
    fn mergeReferenceCount(&mut self) -> IndexResult<i32>;
    fn mergeDictionary(&self) -> Option<&SAMSequenceDictionary>;
    fn mergeNoCoordinateCount(&mut self) -> IndexResult<Option<i64>>;
    fn mergeQueryResults(&mut self, reference: i32) -> IndexResult<Option<Rc<BAMIndexContent>>>;
}
impl BAMIndexMergeSource for Optimized<'_> {
    fn mergeReferenceCount(&mut self) -> IndexResult<i32> {
        self.getNumberOfReferences()
    }
    fn mergeDictionary(&self) -> Option<&SAMSequenceDictionary> {
        self.getBamDictionary()
    }
    fn mergeNoCoordinateCount(&mut self) -> IndexResult<Option<i64>> {
        self.getNoCoordinateCount()
    }
    fn mergeQueryResults(&mut self, reference: i32) -> IndexResult<Option<Rc<BAMIndexContent>>> {
        self.getQueryResults(reference)
    }
}
macro_rules! file_source {
    ($ty:ty) => {
        impl BAMIndexMergeSource for $ty {
            fn mergeReferenceCount(&mut self) -> IndexResult<i32> {
                self.getNumberOfReferences()
            }
            fn mergeDictionary(&self) -> Option<&SAMSequenceDictionary> {
                self.getBamDictionary()
            }
            fn mergeNoCoordinateCount(&mut self) -> IndexResult<Option<i64>> {
                self.getNoCoordinateCount()
            }
            fn mergeQueryResults(
                &mut self,
                reference: i32,
            ) -> IndexResult<Option<Rc<BAMIndexContent>>> {
                Ok(self.getQueryResults(reference)?.cloned().map(Rc::new))
            }
        }
    };
}
file_source!(CachingBAMFileIndex<'_>);
file_source!(DiskBasedBAMFileIndex<'_>);
impl BAMIndexMergeSource for CSIIndex<'_> {
    fn mergeReferenceCount(&mut self) -> IndexResult<i32> {
        Ok(self.getNumberOfReferences())
    }
    fn mergeDictionary(&self) -> Option<&SAMSequenceDictionary> {
        self.getBamDictionary()
    }
    fn mergeNoCoordinateCount(&mut self) -> IndexResult<Option<i64>> {
        self.getNoCoordinateCount()
    }
    fn mergeQueryResults(&mut self, reference: i32) -> IndexResult<Option<Rc<BAMIndexContent>>> {
        self.getQueryResults(reference)?
            .map(|v| v.toBAMIndexContent().map(Rc::new))
            .transpose()
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}
fn offset(offsets: &[i64], index: usize) -> io::Result<i64> {
    offsets.get(index).copied().ok_or_else(|| {
        invalid(format!(
            "Index {index} out of bounds for length {}",
            offsets.len()
        ))
    })
}

enum Destination<'a> {
    Owned(Option<Box<dyn Write + 'a>>),
    NonClosing(&'a mut dyn Write),
}

pub struct BAMIndexMerger<'a> {
    output: Destination<'a>,
    lengths: Vec<i64>,
    references: i32,
    dictionary: Option<SAMSequenceDictionary>,
    indexes: Vec<Rc<RefCell<dyn BAMIndexMergeSource + 'a>>>,
    no_coordinate: i64,
}

impl<'a> BAMIndexMerger<'a> {
    /// A normal output stream is closed when the index writer closes.
    pub fn new(output: impl Write + 'a, headerLength: i64) -> io::Result<Self> {
        Ok(Self::start(
            Destination::Owned(Some(Box::new(output))),
            headerLength,
        ))
    }

    /// For a Java stream whose close is a no-op, such as ByteArrayOutputStream.
    /// Each finish flushes the sink. A later finish appends another index.
    pub fn withNonClosingOutput(output: &'a mut dyn Write, headerLength: i64) -> Self {
        Self::start(Destination::NonClosing(output), headerLength)
    }

    fn start(output: Destination<'a>, headerLength: i64) -> Self {
        Self {
            output,
            lengths: vec![headerLength],
            references: -1,
            dictionary: None,
            indexes: Vec::new(),
            no_coordinate: 0,
        }
    }
    pub fn openIndex(
        stream: impl SeekableStream + 'a,
        dictionary: &SAMSequenceDictionary,
    ) -> IndexResult<Rc<RefCell<Optimized<'a>>>> {
        Ok(Rc::new(RefCell::new(Optimized::new(
            stream,
            Some(dictionary),
        )?)))
    }
    /// The reader must remain open, with no outstanding mutable borrows,
    /// through finish. The merger takes no ownership of the input files.
    pub fn processIndex<I: BAMIndexMergeSource + 'a>(
        &mut self,
        index: &Rc<RefCell<I>>,
        partLength: i64,
    ) -> io::Result<()> {
        self.lengths.push(partLength);
        let mut input = index.try_borrow_mut().map_err(io::Error::other)?;
        let references = input.mergeReferenceCount().map_err(io::Error::other)?;
        if self.references == -1 {
            self.references = references;
            self.dictionary = input.mergeDictionary().cloned();
        }
        if references != self.references {
            return Err(invalid(format!(
                "Cannot merge BAI files with different number of references, {} and {references}.",
                self.references
            )));
        }
        let dictionary = input
            .mergeDictionary()
            .ok_or_else(|| invalid("Missing BAM sequence dictionary"))?;
        let first = self
            .dictionary
            .as_ref()
            .ok_or_else(|| invalid("Missing BAM sequence dictionary"))?;
        dictionary.assertSameDictionary(first).map_err(invalid)?;
        self.indexes.push(index.clone());
        let count=input.mergeNoCoordinateCount().map_err(io::Error::other)?
            .ok_or_else(||invalid("Cannot invoke \"java.lang.Long.longValue()\" because the return value of \"htsjdk.samtools.AbstractBAMFileIndex.getNoCoordinateCount()\" is null"))?;
        self.no_coordinate = self.no_coordinate.wrapping_add(count);
        Ok(())
    }
    /// Offsets are determined entirely by the individual compressed lengths.
    /// The supplied overall length is unused by HTSJDK's BAI merger.
    pub fn finish(&mut self, _dataFileLength: i64) -> io::Result<()> {
        if self.indexes.is_empty() {
            return Err(invalid("Cannot merge zero BAI files"));
        }
        let output: Box<dyn Write + '_> = match &mut self.output {
            Destination::Owned(slot) => slot.take().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    super::SAMException::withMessageAndCause(
                        "Exception opening output stream",
                        io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"),
                    ),
                )
            })?,
            Destination::NonClosing(sink) => Box::new(&mut **sink),
        };
        let mut position = 0i64;
        let offsets = self
            .lengths
            .iter()
            .map(|&n| {
                position = position.wrapping_add(n);
                position
            })
            .collect::<Vec<_>>();
        let mut writer =
            BinaryBAMIndexWriter::new(self.references, output).map_err(io::Error::other)?;
        let result = (|| -> io::Result<()> {
            for reference in 0..self.references {
                let mut results = Vec::with_capacity(self.indexes.len());
                for index in &self.indexes {
                    let mut reader = index.try_borrow_mut().map_err(io::Error::other)?;
                    results.push(
                        reader
                            .mergeQueryResults(reference)
                            .map_err(io::Error::other)?,
                    );
                }
                let merged = Self::merge_content(reference, &results, &offsets)?;
                writer
                    .writeReference(Some(&merged))
                    .map_err(io::Error::other)?;
            }
            writer
                .writeNoCoordinateRecordCount(self.no_coordinate)
                .map_err(io::Error::other)
        })();
        // The Java try-with-resources also closes a partially written index.
        // Keep the first failure if both the merge and the final flush fail.
        result.and(writer.close().map_err(io::Error::other))
    }
    fn merge_content(
        reference: i32,
        parts: &[Option<Rc<BAMIndexContent>>],
        offsets: &[i64],
    ) -> io::Result<BAMIndexContent> {
        let mut bins = Vec::with_capacity(parts.len());
        let mut linear = Vec::with_capacity(parts.len());
        let mut first = i64::MAX;
        let mut last = i64::MIN;
        let mut aligned = 0i64;
        let mut unaligned = 0i64;
        for (i, part) in parts.iter().enumerate() {
            let part = part.as_deref();
            bins.push(part.map(|p| p.getBins()));
            linear.push(part.and_then(BAMIndexContent::getLinearIndexOrNull));
            if let Some(meta) = part.and_then(BAMIndexContent::getMetaData) {
                let shifted = meta.shift(offset(offsets, i)?).map_err(invalid)?;
                if shifted.getFirstOffset() != -1 {
                    first = first.min(shifted.getFirstOffset());
                }
                if shifted.getLastOffset() != 0 {
                    last = last.max(shifted.getLastOffset());
                }
                aligned = aligned.wrapping_add(i64::from(shifted.getAlignedRecordCount()));
                unaligned = unaligned.wrapping_add(i64::from(shifted.getUnalignedRecordCount()));
            }
        }
        if first == i64::MAX {
            first = -1;
        }
        if last == i64::MIN {
            last = -1;
        }
        let metadata = BAMIndexMetaData::fromChunks(Some(&[
            Chunk::new(first, last),
            Chunk::new(aligned, unaligned),
        ]))
        .map_err(io::Error::other)?;
        Ok(BAMIndexContent::new(
            reference,
            Self::mergeBins(&bins, offsets)?,
            metadata,
            Self::mergeLinearIndexes(reference, &linear, offsets)?,
        ))
    }
    /// The returned list uses dense slots in ascending order of input slot.
    /// Each Bin retains the original bin number written to the BAI file.
    pub fn mergeBins(binLists: &[Option<&BinList>], offsets: &[i64]) -> io::Result<BinList> {
        let max = binLists
            .iter()
            .flatten()
            .map(|list| list.maxBinNumber)
            .max()
            .unwrap_or(0);
        let mut total = binLists.iter().flatten().fold(0i32, |n, list| {
            n.wrapping_add(list.getNumberOfNonNullBins())
        });
        let mut merged = Vec::new();
        let mut group = Vec::new();
        for slot in 0..=max {
            for (i, entry) in binLists.iter().enumerate() {
                let Some(list) = entry else {
                    continue;
                };
                if let Some(bin) = list.getBin(slot).map_err(invalid)? {
                    group.push(bin.shift(offset(offsets, i)?).map_err(invalid)?);
                }
            }
            if group.is_empty() {
                continue;
            }
            total = total.wrapping_sub(group.len() as i32 - 1);
            let bin = Self::combine(&mut group)?;
            merged.push(Some(bin));
            group.clear();
        }
        Ok(BinList::new(merged, total))
    }
    fn combine(bins: &mut Vec<Bin>) -> io::Result<Bin> {
        if bins.len() == 1 {
            return Ok(bins.remove(0));
        }
        let first = bins
            .first()
            .ok_or_else(|| invalid("Cannot merge empty bins"))?;
        let reference = first.getReferenceSequence();
        let number = first.getBinNumber();
        let mut chunks = Vec::new();
        for bin in bins.iter() {
            if bin.getReferenceSequence() != reference {
                return Err(invalid(format!(
                    "Bins have different reference sequences, {} and {reference}.",
                    bin.getReferenceSequence()
                )));
            }
            if bin.getBinNumber() != number {
                return Err(invalid(format!(
                    "Bins have different numbers, {} and {number}.",
                    bin.getBinNumber()
                )));
            }
            chunks.extend_from_slice(bin.getChunkList());
        }
        chunks.sort_by(|a, b| a.compareTo(b).cmp(&0));
        let mut merged = Bin::new(reference, number);
        for chunk in chunks {
            merged.addChunk(chunk).map_err(invalid)?;
        }
        Ok(merged)
    }
    /// A zero offset can identify the first record in a headerless part.
    /// Only -1 represents an uninitialized window during the merge.
    pub fn mergeLinearIndexes(
        referenceSequence: i32,
        linearIndexes: &[Option<&LinearIndex>],
        offsets: &[i64],
    ) -> io::Result<LinearIndex> {
        let mut size = 0usize;
        for index in linearIndexes.iter().flatten() {
            if index.getIndexStart() != 0 {
                return Err(invalid(
                    "Cannot merge linear indexes that don't all start at zero",
                ));
            }
            size = size.max(index.getIndexEntries().len());
        }
        let mut entries = vec![-1; size];
        for (i, index) in linearIndexes.iter().enumerate() {
            let Some(index) = index else {
                continue;
            };
            for (target, &value) in entries.iter_mut().zip(index.getIndexEntries()) {
                if *target == -1 && value != -1 {
                    *target = Pointer::shift(value, offset(offsets, i)?).map_err(invalid)?;
                }
            }
        }
        let mut previous = 0;
        for entry in &mut entries {
            if *entry == -1 {
                *entry = previous;
            } else {
                previous = *entry;
            }
        }
        Ok(LinearIndex::new(referenceSequence, 0, entries))
    }
}
impl<'a, I: BAMIndexMergeSource + 'a> IndexMerger<Rc<RefCell<I>>> for BAMIndexMerger<'a> {
    type Output = Box<dyn Write + 'a>;
    fn new(output: Self::Output, header_length: i64) -> io::Result<Self> {
        Self::new(output, header_length)
    }
    fn processIndex(&mut self, index: &Rc<RefCell<I>>, part_length: i64) -> io::Result<()> {
        Self::processIndex(self, index, part_length)
    }
    fn finish(&mut self, data_file_length: i64) -> io::Result<()> {
        Self::finish(self, data_file_length)
    }
}
