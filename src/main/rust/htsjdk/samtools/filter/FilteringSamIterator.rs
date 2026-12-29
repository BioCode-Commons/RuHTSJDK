/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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

//! Eager filtering of SAM records with optional query-name pairing.
#![allow(non_snake_case)]

use super::super::{
    util::{CloseableIterator, IteratorError},
    SAMRecord, SAMRecordError, SAMRecordIterator, SamPairError, SamPairUtil, SamReadIterator,
    SamReaderError, SortOrder,
};
use super::SamRecordFilter;
use std::{error::Error, fmt};

/// Diagnostics from the source, pair assertion, filter or checked next call.
#[derive(Debug)]
pub enum FilteringIteratorError {
    NoSuchElementException,
    Record(SAMRecordError),
    Mate(SamPairError),
    Reader(Box<SamReaderError>),
}
impl FilteringIteratorError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::NoSuchElementException => "java.util.NoSuchElementException",
            Self::Record(e) => e.className(),
            Self::Mate(e) => e.className(),
            Self::Reader(e) => e.className(),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::NoSuchElementException => Some("Iterator has no more elements.".into()),
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Mate(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Reader(e) => e.getMessage(),
        }
    }
}

impl From<SAMRecordError> for FilteringIteratorError {
    fn from(error: SAMRecordError) -> Self {
        Self::Record(error)
    }
}
impl From<SamPairError> for FilteringIteratorError {
    fn from(error: SamPairError) -> Self {
        Self::Mate(error)
    }
}
impl From<SamReaderError> for FilteringIteratorError {
    fn from(error: SamReaderError) -> Self {
        Self::Reader(Box::new(error))
    }
}
impl fmt::Display for FilteringIteratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .as_deref()
                .unwrap_or_else(|| self.className()),
        )
    }
}
impl Error for FilteringIteratorError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::NoSuchElementException => None,
            Self::Record(e) => Some(e),
            Self::Mate(e) => Some(e),
            Self::Reader(e) => Some(e.as_ref()),
        }
    }
}
type FilterResult<T> = Result<T, FilteringIteratorError>;

/// Construction finds the first passing record. There are two distinct
/// lookahead slots, one for the raw source and one for the filtered output.
/// A failure fetching a replacement leaves the corresponding slot intact.
pub struct FilteringSamIterator<I, F, T = SAMRecord> {
    source: I,
    pull: fn(&mut I) -> FilterResult<Option<T>>,
    close_source: fn(&mut I),
    filter: F,
    /// The filter can change a record that the iterator owns.
    test: fn(&mut F, &mut T) -> Result<bool, SAMRecordError>,
    by_pair: bool,
    peek: Option<T>,
    pending: Option<T>,
}

impl<I: Iterator<Item = SAMRecord>, F: SamRecordFilter> FilteringSamIterator<I, F> {
    /// Ordinary iterator with single-record filtering.
    pub fn new(source: I, filter: F) -> FilterResult<Self> {
        Self::withPairFiltering(source, filter, false)
    }

    /// Plain Rust iterators have no explicit close or sort-order operation.
    /// Use the corresponding source-specific constructor to forward those.
    pub fn withPairFiltering(source: I, filter: F, filterByPair: bool) -> FilterResult<Self> {
        Self::wrap(
            source,
            filter,
            F::filterOutMut,
            filterByPair,
            |s| Ok(s.next()),
            |_| {},
        )
    }
}

impl<I: CloseableIterator<Item = SAMRecord>, F: SamRecordFilter> FilteringSamIterator<I, F> {
    pub fn fromCloseable(source: I, filter: F, filterByPair: bool) -> FilterResult<Self> {
        Self::wrap(
            source,
            filter,
            F::filterOutMut,
            filterByPair,
            |s| Ok(if s.hasNext() { s.next() } else { None }),
            I::close,
        )
    }
}

impl<I: SAMRecordIterator, F: SamRecordFilter> FilteringSamIterator<I, F> {
    /// Assert query-name ordering before the first read in pair mode.
    pub fn fromSamRecordIterator(
        mut source: I,
        filter: F,
        filterByPair: bool,
    ) -> FilterResult<Self> {
        if filterByPair {
            source.assertSorted(Some(SortOrder::queryname));
        }
        Self::fromFallibleCloseable(source, filter, filterByPair)
    }
}

impl<'a, F: SamRecordFilter> FilteringSamIterator<SamReadIterator<'a>, F> {
    /// Preserve the read, indexing and validation errors from a SamReader.
    pub fn fromReader(
        mut source: SamReadIterator<'a>,
        filter: F,
        filterByPair: bool,
    ) -> FilterResult<Self> {
        if filterByPair {
            source.assertSorted(SortOrder::queryname);
        }
        Self::fromFallibleCloseable(source, filter, filterByPair)
    }
}

impl<I, F: SamRecordFilter> FilteringSamIterator<I, F> {
    /// Fallible sources without a sort-order assertion, including another
    /// FilteringSamIterator or a SAMTextRecordIterator.
    pub fn fromFallibleCloseable<E>(source: I, filter: F, filterByPair: bool) -> FilterResult<Self>
    where
        I: CloseableIterator<Item = Result<SAMRecord, E>>,
        E: Into<FilteringIteratorError>,
    {
        Self::wrap(
            source,
            filter,
            F::filterOutMut,
            filterByPair,
            |s| {
                if s.hasNext() {
                    s.next().transpose().map_err(Into::into)
                } else {
                    Ok(None)
                }
            },
            I::close,
        )
    }

    pub fn fromResults<E>(source: I, filter: F, filterByPair: bool) -> FilterResult<Self>
    where
        I: Iterator<Item = Result<SAMRecord, E>>,
        E: Into<FilteringIteratorError>,
    {
        Self::wrap(
            source,
            filter,
            F::filterOutMut,
            filterByPair,
            |s| s.next().transpose().map_err(Into::into),
            |_| {},
        )
    }
}

impl<'a, I: Iterator<Item = &'a SAMRecord>, F: SamRecordFilter>
    FilteringSamIterator<I, F, &'a SAMRecord>
{
    /// Filter an existing collection without cloning bases, qualities or tags.
    /// The caller owns the records for the lifetime of the iterator and its results.
    pub fn fromBorrowed(source: I, filter: F, filterByPair: bool) -> FilterResult<Self> {
        Self::wrap(
            source,
            filter,
            |filter, record| filter.filterOut(record),
            filterByPair,
            |s| Ok(s.next()),
            |_| {},
        )
    }

    /// Borrow records while retaining the source's explicit close operation.
    pub fn fromBorrowedCloseable(source: I, filter: F, filterByPair: bool) -> FilterResult<Self>
    where
        I: CloseableIterator<Item = &'a SAMRecord>,
    {
        Self::wrap(
            source,
            filter,
            |filter, record| filter.filterOut(record),
            filterByPair,
            |s| Ok(if s.hasNext() { s.next() } else { None }),
            I::close,
        )
    }
}

impl<I, F: SamRecordFilter, T: std::borrow::Borrow<SAMRecord>> FilteringSamIterator<I, F, T> {
    fn wrap(
        mut source: I,
        filter: F,
        test: fn(&mut F, &mut T) -> Result<bool, SAMRecordError>,
        by_pair: bool,
        pull: fn(&mut I) -> FilterResult<Option<T>>,
        close_source: fn(&mut I),
    ) -> FilterResult<Self> {
        let peek = pull(&mut source)?;
        let mut iterator = Self {
            source,
            pull,
            close_source,
            filter,
            test,
            by_pair,
            peek,
            pending: None,
        };
        iterator.pending = iterator.get_next_record()?;
        Ok(iterator)
    }

    pub fn hasNext(&self) -> bool {
        self.pending.is_some()
    }

    /// Java next() computes the subsequent passing record before returning
    /// the current one. A caller may catch an error and retry.
    pub fn nextOrError(&mut self) -> FilterResult<T> {
        if self.pending.is_none() {
            return Err(FilteringIteratorError::NoSuchElementException);
        }
        let next = self.get_next_record()?;
        std::mem::replace(&mut self.pending, next)
            .ok_or(FilteringIteratorError::NoSuchElementException)
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Remove() not supported by FilteringSamIterator",
        )))
    }

    /// Delegate every close call without dropping the prefetched records.
    pub fn close(&mut self) {
        (self.close_source)(&mut self.source)
    }

    // PeekableIterator.next() reads ahead before handing over its old slot.
    // A Rust source error must be raised during that read, never peeked as
    // though it were the mate.
    fn advance(&mut self) -> FilterResult<Option<T>> {
        if self.peek.is_none() {
            return Ok(None);
        }
        let next = (self.pull)(&mut self.source)?;
        Ok(std::mem::replace(&mut self.peek, next))
    }

    fn get_next_record(&mut self) -> FilterResult<Option<T>> {
        while let Some(mut record) = self.advance()? {
            let current: &SAMRecord = record.borrow();
            let paired = self.by_pair && current.getReadPairedFlag();
            if paired && current.getFirstOfPairFlag()? {
                if let Some(mate) = self.peek.as_ref() {
                    let mate: &SAMRecord = mate.borrow();
                    SamPairUtil::assertMate(current, mate)?;
                    if self.filter.filterOutPair(current, mate)? {
                        self.advance()?;
                        continue;
                    }
                    return Ok(Some(record));
                }
            }
            // A second end is presumed to have passed together with its
            // first end. A lone trailing first end uses the single filter.
            if (paired && current.getSecondOfPairFlag()?)
                || !(self.test)(&mut self.filter, &mut record)?
            {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }
}

impl<I, F: SamRecordFilter, T: std::borrow::Borrow<SAMRecord>> Iterator
    for FilteringSamIterator<I, F, T>
{
    type Item = FilterResult<T>;
    fn next(&mut self) -> Option<Self::Item> {
        self.hasNext().then(|| self.nextOrError())
    }
}
impl<I, F: SamRecordFilter, T: std::borrow::Borrow<SAMRecord>> CloseableIterator
    for FilteringSamIterator<I, F, T>
{
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn close(&mut self) {
        Self::close(self)
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Self::remove(self)
    }
}
