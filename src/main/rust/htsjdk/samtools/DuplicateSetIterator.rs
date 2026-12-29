/*
 * The MIT License
 *
 * Copyright (c) 2015 The Broad Institute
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

//! Streaming duplicate sets. The optional presort uses the same comparator
//! for the BAM spill runs, their merge, and every set returned to the caller.
#![allow(non_snake_case)]

use super::{
    util::{
        CloseableIterator, IteratorError, Log, ProgressLogger, SortingCollection,
        SortingCollectionCodec, SortingError,
    },
    BAMRecordCodec, DuplicateSet, SAMException, SAMFileHeader, SAMFileWriterImpl, SAMRecord,
    SAMRecordComparator, SAMRecordDuplicateComparator, SAMRecordError, SamReaderError,
    ScoringStrategy,
};
use std::{
    error::Error,
    fmt, io,
    sync::{Arc, OnceLock},
};

type Result<T> = std::result::Result<T, DuplicateSetIteratorError>;
type Source<'a> = Box<dyn CloseableIterator<Item = Result<SAMRecord>> + 'a>;
type Comparator = Arc<SAMRecordDuplicateComparator>;

#[derive(Debug)]
pub enum DuplicateSetIteratorError {
    Reader(SamReaderError),
    Sorting(SortingError),
    Sam(SAMException),
}
impl DuplicateSetIteratorError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Reader(e) => e.className(),
            Self::Sorting(e) => e.className(),
            Self::Sam(e) => e.getClassName(),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Reader(e) => e.getMessage(),
            Self::Sorting(e) => e.getMessage(),
            Self::Sam(e) => e.getMessage().map(str::to_owned),
        }
    }
}
impl fmt::Display for DuplicateSetIteratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reader(e) => fmt::Display::fmt(e, f),
            Self::Sorting(e) => fmt::Display::fmt(e, f),
            Self::Sam(e) => fmt::Display::fmt(e, f),
        }
    }
}
impl Error for DuplicateSetIteratorError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Reader(e) => Some(e),
            Self::Sorting(e) => Some(e),
            Self::Sam(e) => Some(e),
        }
    }
}
impl From<SAMRecordError> for DuplicateSetIteratorError {
    fn from(error: SAMRecordError) -> Self {
        Self::Reader(error.into())
    }
}
impl From<SamReaderError> for DuplicateSetIteratorError {
    fn from(error: SamReaderError) -> Self {
        Self::Reader(error)
    }
}
impl From<SortingError> for DuplicateSetIteratorError {
    fn from(error: SortingError) -> Self {
        Self::Sorting(error)
    }
}

/// Accept ordinary records as well as fallible reader and sorter items.
pub trait DuplicateSetInput {
    fn intoDuplicateSetRecord(self) -> Result<SAMRecord>;
}
impl DuplicateSetInput for SAMRecord {
    fn intoDuplicateSetRecord(self) -> Result<SAMRecord> {
        Ok(self)
    }
}
impl<E: Into<DuplicateSetIteratorError>> DuplicateSetInput for std::result::Result<SAMRecord, E> {
    fn intoDuplicateSetRecord(self) -> Result<SAMRecord> {
        self.map_err(Into::into)
    }
}
struct Records<I>(I);
impl<I: CloseableIterator> Iterator for Records<I>
where
    I::Item: DuplicateSetInput,
{
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(DuplicateSetInput::intoDuplicateSetRecord)
    }
}
impl<I: CloseableIterator> CloseableIterator for Records<I>
where
    I::Item: DuplicateSetInput,
{
    fn hasNext(&mut self) -> bool {
        self.0.hasNext()
    }
    fn close(&mut self) {
        self.0.close();
    }
}

// Equivalence: EQH-DUPLICATE-SORT
/// A private sort run always has a header and borrows its streams.
#[derive(Clone)]
struct DuplicateCodec {
    header: Arc<SAMFileHeader>,
    warned: bool,
}
impl SortingCollectionCodec<SAMRecord> for DuplicateCodec {
    fn encode(&mut self, value: &SAMRecord, out: &mut dyn io::Write) -> io::Result<()> {
        BAMRecordCodec::encode_mate_spill(value, out, &mut self.warned)
    }
    fn decode(&mut self, input: &mut dyn io::Read) -> io::Result<Option<SAMRecord>> {
        BAMRecordCodec::decode_spill(input, &self.header)
    }
}

pub struct DuplicateSetIterator<'a> {
    source: Source<'a>,
    current: DuplicateSet,
    comparator: Comparator,
    comparison_error: Arc<OnceLock<SAMRecordError>>,
}
impl<'a> DuplicateSetIterator<'a> {
    pub fn new<I>(iterator: I, header: impl Into<Arc<SAMFileHeader>>) -> Result<Self>
    where
        I: CloseableIterator + 'a,
        I::Item: DuplicateSetInput,
    {
        Self::withPresorted(iterator, header, false)
    }
    pub fn withPresorted<I>(
        iterator: I,
        header: impl Into<Arc<SAMFileHeader>>,
        preSorted: bool,
    ) -> Result<Self>
    where
        I: CloseableIterator + 'a,
        I::Item: DuplicateSetInput,
    {
        Self::withComparator(iterator, header, preSorted, None)
    }
    pub fn withComparator<I>(
        iterator: I,
        header: impl Into<Arc<SAMFileHeader>>,
        preSorted: bool,
        comparator: Option<Comparator>,
    ) -> Result<Self>
    where
        I: CloseableIterator + 'a,
        I::Item: DuplicateSetInput,
    {
        Self::withOptions(iterator, header, preSorted, comparator, None)
    }
    // Equivalence: EQH-DUPLICATE-SORT
    pub fn withOptions<I>(
        iterator: I,
        header: impl Into<Arc<SAMFileHeader>>,
        preSorted: bool,
        comparator: Option<Comparator>,
        log: Option<&Log>,
    ) -> Result<Self>
    where
        I: CloseableIterator + 'a,
        I::Item: DuplicateSetInput,
    {
        let header = header.into();
        let comparator = comparator
            .unwrap_or_else(|| Arc::new(SAMRecordDuplicateComparator::withHeader(&header)));
        let comparison_error = Arc::new(OnceLock::new());
        let mut input = Records(iterator);
        let source: Source<'a> = if preSorted {
            Box::new(input)
        } else {
            let mut progress = log.map(|logger| {
                let progress = ProgressLogger::withFrequency(logger.clone(), 100_000)
                    .expect("positive frequency")
                    .withoutLog();
                logger.info(["Duplicate set iterator initializing."]);
                progress
            });
            let cmp = comparator.clone();
            // Differences of coordinates can overflow, and a comparison can fail.
            let mut sorter = SortingCollection::newFallible(
                DuplicateCodec {
                    header,
                    warned: false,
                },
                move |a: &SAMRecord, b: &SAMRecord| cmp.compare(a, b),
                comparison_error.clone(),
                SAMFileWriterImpl::getDefaultMaxRecordsInRam(),
                [std::env::temp_dir()],
            )?;
            // Only encode records whose CIGAR the comparator has already
            // read. A first decode can print a warning or fail just once.
            sorter.encode_in_pool(|record, bytes| {
                if !record.has_decoded_cigar() {
                    return Ok(false);
                }
                BAMRecordCodec::encode_ahead(record, bytes)
            });
            while input.hasNext() {
                let Some(row) = input.next() else {
                    break;
                };
                let row = row?;
                let position = progress.as_ref().map(|logger| {
                    let name = row.shared_reference_name();
                    let named = name.as_ref() != SAMRecord::NO_ALIGNMENT_REFERENCE_NAME;
                    // Preserve the lazy lookup and its failure. Only a reporting
                    // row can need a copy after ownership passes to the sorter.
                    let read = row.tryGetReadName();
                    (
                        named.then(|| name.clone()),
                        if named { row.getAlignmentStart() } else { 0 },
                        read.map(|name| {
                            name.filter(|_| logger.untilReport() == 1)
                                .map(str::to_owned)
                        }),
                    )
                });
                let result = sorter.add(row);
                if let Some(failed) = comparison_error.get() {
                    return Err(failed.clone().into());
                }
                result?;
                if let (Some(logger), Some((name, start, read))) = (&mut progress, position) {
                    logger.recordNamed(name.as_deref(), start, read?.as_deref());
                }
            }
            input.close();
            let sorted = sorter.intoOwnedIterator();
            if let Some(failed) = comparison_error.get() {
                return Err(failed.clone().into());
            }
            let sorted = sorted?;
            if let Some(logger) = log {
                logger.info(["Duplicate set iterator initialized."]);
            }
            Box::new(Records(sorted))
        };
        let mut result = Self {
            source,
            current: DuplicateSet::withComparator(comparator.clone()),
            comparator,
            comparison_error,
        };
        if result.hasNext() {
            if let Some(first) = result.pull()? {
                result.current.add(first)?;
            }
        }
        Ok(result)
    }

    fn pull(&mut self) -> Result<Option<SAMRecord>> {
        let row = self.source.next();
        if let Some(failed) = self.comparison_error.get() {
            return Err(failed.clone().into());
        }
        row.transpose()
    }
    fn take_set(&mut self) -> DuplicateSet {
        std::mem::replace(
            &mut self.current,
            DuplicateSet::withComparator(self.comparator.clone()),
        )
    }

    /// A strategy set after construction does not affect the completed sort.
    #[deprecated(note = "Set the scoring strategy on the comparator before creating the iterator")]
    pub fn setScoringStrategy(&self, strategy: ScoringStrategy) {
        self.comparator.setScoringStrategy(strategy);
    }
    pub fn hasNext(&mut self) -> bool {
        !self.current.isEmpty() || self.source.hasNext()
    }
    /// Java next() also returns a fresh empty set after exhaustion.
    pub fn nextSet(&mut self) -> Result<DuplicateSet> {
        while self.source.hasNext() {
            let Some(record) = self.pull()? else {
                break;
            };
            let Some(representative) = self.current.getRepresentative() else {
                self.current.add(record)?;
                continue;
            };
            if representative.getReadUnmappedFlag() || representative.isSecondaryOrSupplementary() {
                let result = self.take_set();
                self.current.add(record)?;
                return Ok(result);
            }
            let (cmp, rejected) = self.current.tryAdd(record)?;
            if let Some(record) = rejected {
                if cmp > 0 {
                    let representative = self.current.getRepresentative().expect("existing set");
                    return Err(DuplicateSetIteratorError::Sam(SAMException::withMessage(
                        format!(
                            "The input records were not sorted in duplicate order:\n{}\n{}",
                            representative.getSAMString()?,
                            record.getSAMString()?
                        ),
                    )));
                }
                let result = self.take_set();
                self.current.add(record)?;
                return Ok(result);
            }
        }
        Ok(self.take_set())
    }
    pub fn close(&mut self) {
        self.source.close();
    }
    pub fn remove(&mut self) {}
}
impl Iterator for DuplicateSetIterator<'_> {
    type Item = Result<DuplicateSet>;
    fn next(&mut self) -> Option<Self::Item> {
        self.hasNext().then(|| self.nextSet())
    }
}
impl CloseableIterator for DuplicateSetIterator<'_> {
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn close(&mut self) {
        Self::close(self);
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Ok(())
    }
}
