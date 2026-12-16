/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Iterate over records overlapping ordered, nonoverlapping intervals.
#![allow(non_snake_case)]

use super::super::{
    filter::{FilteringIteratorError, IntervalFilter, SamRecordFilter},
    BAMFileReaderError, QueryInterval, SAMRecord, SamReadIterator, SamReader, SamReaderError,
};
use super::{CloseableIterator, Interval, IteratorError};

#[derive(Clone, Copy, Debug, Default)]
pub struct SamRecordIntervalIteratorFactory;
impl SamRecordIntervalIteratorFactory {
    pub const fn new() -> Self {
        Self
    }

    /// Use the reader's index only when requested and available. For an
    /// unindexed scan, stop as soon as the input has passed the last target.
    pub fn makeSamRecordIntervalIterator<'reader, 'input>(
        &self,
        reader: &'reader mut dyn SamReader<'input>,
        uniqueIntervals: &[Interval],
        useIndex: bool,
    ) -> Result<SamRecordIntervalIterator<'reader>, SamReaderError> {
        let indexed = reader.hasIndex() && useIndex;
        let header = reader
            .getFileHeader()
            .ok_or_else(|| SamReaderError::illegal_state("File reader is closed"))?;
        if indexed {
            let mut queries = Vec::with_capacity(uniqueIntervals.len());
            for interval in uniqueIntervals {
                queries.push(
                    QueryInterval::new(
                        header.getSequenceIndex(interval.getContig()),
                        interval.getStart(),
                        interval.getEnd(),
                    )
                    .map_err(SamReaderError::illegal_argument)?,
                );
            }
            return Ok(SamRecordIntervalIterator {
                source: reader.queryOverlapping(&queries)?,
                scan: None,
            });
        }
        let stop = uniqueIntervals.last().map_or((-1, -1), |last| {
            (header.getSequenceIndex(last.getContig()), last.getEnd())
        });
        let filter = IntervalFilter::new(uniqueIntervals, header)?;
        let mut source = reader.iterator()?;
        let mut scan = StopAfterFilteringIterator {
            filter,
            stop,
            pending: None,
        };
        scan.pending = scan.get_next_record(&mut source)?;
        Ok(SamRecordIntervalIterator {
            source,
            scan: Some(scan),
        })
    }
}

struct StopAfterFilteringIterator {
    filter: IntervalFilter,
    stop: (i32, i32),
    pending: Option<SAMRecord>,
}

impl StopAfterFilteringIterator {
    fn get_next_record(
        &mut self,
        source: &mut SamReadIterator<'_>,
    ) -> Result<Option<SAMRecord>, SamReaderError> {
        while source.hasNext() {
            let Some(record) = source.next().transpose()? else {
                return Ok(None);
            };
            let index = record.getReferenceIndex()?;
            if index == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX
                || (index, record.getAlignmentStart()) > self.stop
            {
                break;
            }
            if !self.filter.filterOut(&record)? {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }
}

/// Indexed sources are forwarded directly. Sequential sources prefetch
/// one passing record and retain it if the next read fails.
pub struct SamRecordIntervalIterator<'reader> {
    source: SamReadIterator<'reader>,
    scan: Option<StopAfterFilteringIterator>,
}
impl SamRecordIntervalIterator<'_> {
    pub fn hasNext(&mut self) -> bool {
        match &self.scan {
            Some(scan) => scan.pending.is_some(),
            None => self.source.hasNext(),
        }
    }

    /// Java next() distinguishes an exhausted scan from an exhausted BAM query.
    pub fn nextOrError(&mut self) -> Result<SAMRecord, FilteringIteratorError> {
        match self.next() {
            Some(record) => record.map_err(Into::into),
            None if self.scan.is_some() => Err(FilteringIteratorError::NoSuchElementException),
            None => Err(SamReaderError::Bam(BAMFileReaderError::NoSuchElement(
                "BAMQueryFilteringIterator: no next element available".into(),
            ))
            .into()),
        }
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        if self.scan.is_some() {
            Err(IteratorError::UnsupportedOperationException(Some(
                "Remove() not supported by FilteringSamIterator",
            )))
        } else {
            self.source.remove()
        }
    }

    pub fn close(&mut self) {
        self.source.close()
    }
}

impl Iterator for SamRecordIntervalIterator<'_> {
    type Item = Result<SAMRecord, SamReaderError>;
    fn next(&mut self) -> Option<Self::Item> {
        let Some(scan) = self.scan.as_mut() else {
            return self.source.next();
        };
        scan.pending.as_ref()?;
        match scan.get_next_record(&mut self.source) {
            Ok(next) => std::mem::replace(&mut scan.pending, next).map(Ok),
            Err(e) => Some(Err(e)),
        }
    }
}

impl CloseableIterator for SamRecordIntervalIterator<'_> {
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
