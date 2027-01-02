//! Stateful filtering of ordered BAM records over optimized query intervals.
#![allow(non_snake_case)]

use super::{
    util::CoordMath, BAMIteratorFilter, BAMRecord, BAMRecordError, FilteringIteratorState,
    IntervalComparison, QueryInterval, SAMRecord, SAMRecordError,
};

#[derive(Clone, Debug)]
pub struct BAMQueryMultipleIntervalsIteratorFilter {
    intervals: Vec<QueryInterval>,
    contained: bool,
    index: usize,
}
impl BAMQueryMultipleIntervalsIteratorFilter {
    pub fn new(intervals: impl Into<Vec<QueryInterval>>, contained: bool) -> Self {
        Self {
            intervals: intervals.into(),
            contained,
            index: 0,
        }
    }
    fn compare(
        interval: &QueryInterval,
        reference: i32,
        start: i32,
        end: i32,
    ) -> IntervalComparison {
        use IntervalComparison::*;
        let last = if interval.end <= 0 {
            i32::MAX
        } else {
            interval.end
        };
        if interval.referenceIndex < reference {
            BEFORE
        } else if interval.referenceIndex > reference {
            AFTER
        } else if last < start {
            BEFORE
        } else if end < interval.start {
            AFTER
        } else if CoordMath::encloses(interval.start, last, start, end) {
            CONTAINED
        } else {
            OVERLAPPING
        }
    }
    pub fn compareIntervalToRecord(
        interval: &QueryInterval,
        record: &SAMRecord,
    ) -> Result<IntervalComparison, SAMRecordError> {
        let start = record.getAlignmentStart();
        let end = if record.getReadUnmappedFlag() && start != SAMRecord::NO_ALIGNMENT_START {
            start
        } else {
            record.getAlignmentEnd()?
        };
        Ok(Self::compare(
            interval,
            record.getReferenceIndex()?,
            start,
            end,
        ))
    }
    pub(crate) fn compareIntervalToBAMRecord(
        interval: &QueryInterval,
        record: &mut BAMRecord,
    ) -> Result<IntervalComparison, BAMRecordError> {
        let start = record.getAlignmentStart();
        let end = if record.getReadUnmappedFlag() && start != SAMRecord::NO_ALIGNMENT_START {
            start
        } else {
            record.getAlignmentEnd()?
        };
        Ok(Self::compare(
            interval,
            record.getReferenceIndex()?,
            start,
            end,
        ))
    }
    fn advance<E>(
        &mut self,
        mut compare: impl FnMut(&QueryInterval) -> Result<IntervalComparison, E>,
    ) -> Result<FilteringIteratorState, E> {
        use FilteringIteratorState::*;
        use IntervalComparison::*;
        while let Some(interval) = self.intervals.get(self.index) {
            match compare(interval)? {
                BEFORE => self.index += 1,
                AFTER => return Ok(CONTINUE_ITERATION),
                CONTAINED => return Ok(MATCHES_FILTER),
                OVERLAPPING => {
                    return Ok(if self.contained {
                        CONTINUE_ITERATION
                    } else {
                        MATCHES_FILTER
                    })
                }
            }
        }
        Ok(STOP_ITERATION)
    }
}
impl BAMIteratorFilter for BAMQueryMultipleIntervalsIteratorFilter {
    fn compareToFilter(
        &mut self,
        record: &SAMRecord,
    ) -> Result<FilteringIteratorState, SAMRecordError> {
        self.advance(|interval| Self::compareIntervalToRecord(interval, record))
    }
    fn compareToBAMFilter(
        &mut self,
        record: &mut BAMRecord,
    ) -> Result<FilteringIteratorState, BAMRecordError> {
        self.advance(|interval| Self::compareIntervalToBAMRecord(interval, record))
    }
}
