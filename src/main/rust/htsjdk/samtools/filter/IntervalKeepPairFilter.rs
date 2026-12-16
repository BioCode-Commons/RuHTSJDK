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

//! Keep primary pairs when the read or its mapped mate overlaps an interval.
#![allow(non_snake_case)]

use super::super::{
    util::{Interval, Locatable, OverlapDetector},
    SAMAttributeError, SAMRecord, SAMRecordError, SAMUtils, SAMUtilsError,
};
use super::SamRecordFilter;

pub struct IntervalKeepPairFilter {
    detector: OverlapDetector<Interval>,
}

// Avoid copying the reference name for a transient overlap query.
struct Query<'a>(&'a str, i32, i32);
impl Locatable for Query<'_> {
    fn getContig(&self) -> Option<&str> {
        Some(self.0)
    }
    fn getStart(&self) -> i32 {
        self.1
    }
    fn getEnd(&self) -> i32 {
        self.2
    }
}

impl IntervalKeepPairFilter {
    pub fn new(intervals: &[Interval]) -> Result<Self, SAMRecordError> {
        Ok(Self {
            detector: OverlapDetector::create(intervals)
                .map_err(SAMRecordError::IllegalArgument)?,
        })
    }

    fn has_overlaps(&self, reference: &str, start: i32, end: i32) -> bool {
        self.detector.overlapsAny(&Query(reference, start, end))
    }
}

impl SamRecordFilter for IntervalKeepPairFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        if record.isSecondaryOrSupplementary() || !record.getReadPairedFlag() {
            return Ok(true);
        }
        if !record.getReadUnmappedFlag()
            && self.has_overlaps(
                record.getReferenceName(),
                record.getStart(),
                record.getEnd()?,
            )
        {
            return Ok(false);
        }
        if record.getMateUnmappedFlag()? {
            return Ok(true);
        }
        // Do not require MC when the read itself already overlaps.
        let end = SAMUtils::getMateAlignmentEnd(record).map_err(|error| match error {
            SAMUtilsError::Record(record_error) => record_error,
            other => SAMAttributeError::Sam(other.getMessage()).into(),
        })?;
        Ok(!self.has_overlaps(
            record.getMateReferenceName(),
            record.getMateAlignmentStart(),
            end,
        ))
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? && self.filterOut(second)?)
    }
}
