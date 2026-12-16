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

//! Linear overlap scan for coordinate-sorted records and ordered intervals.
#![allow(non_snake_case)]

use super::super::{
    util::{Interval, IntervalUtil},
    SAMAttributeError, SAMFileHeader, SAMRecord, SAMRecordError,
};
use super::SamRecordFilter;

/// The cursor advances monotonically. Process records in coordinate order
/// and create a new filter when restarting a scan.
pub struct IntervalFilter {
    intervals: std::vec::IntoIter<(i32, i32, i32)>,
    current: Option<(i32, i32, i32)>,
}

impl IntervalFilter {
    /// Validate once, then retain just the ordered coordinates and sequence
    /// indices. This leaves the originating header available to its reader.
    pub fn new(intervals: &[Interval], header: &SAMFileHeader) -> Result<Self, SAMRecordError> {
        IntervalUtil::assertOrderedNonOverlapping(intervals, header.getSequenceDictionary())
            .map_err(|message| {
                if message.starts_with("Cannot invoke ") {
                    SAMRecordError::NullPointer(message)
                } else {
                    SAMAttributeError::Sam(message).into()
                }
            })?;
        let mut intervals = intervals
            .iter()
            .map(|interval| {
                (
                    header.getSequenceIndex(interval.getContig()),
                    interval.getStart(),
                    interval.getEnd(),
                )
            })
            .collect::<Vec<_>>()
            .into_iter();
        let current = intervals.next();
        Ok(Self { intervals, current })
    }
}

impl SamRecordFilter for IntervalFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        // The empty or exhausted list never consults the record's header.
        if self.current.is_none() {
            return Ok(true);
        }
        let reference = record.getReferenceIndex()?;
        while let Some((index, start, end)) = self.current {
            if index < reference || (index == reference && end < record.getAlignmentStart()) {
                self.current = self.intervals.next();
            } else {
                return Ok(index != reference || start > record.getAlignmentEnd()?);
            }
        }
        Ok(true)
    }

    fn filterOutPair(
        &mut self,
        _first: &SAMRecord,
        _second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Err(SAMRecordError::UnsupportedOperation(
            "Paired IntervalFilter filter cannot be implemented, use IntervalKeepPairFilter."
                .into(),
        ))
    }
}
