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

//! Ordered composition of record filters.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError};
use super::SamRecordFilter;

/// Evaluate each filter in order until one rejects the input or returns
/// an error. An empty collection accepts every record and every pair.
#[derive(Default)]
pub struct AggregateFilter<'a> {
    filters: Vec<Box<dyn SamRecordFilter + 'a>>,
}

impl<'a> AggregateFilter<'a> {
    /// Each boxed filter can be owned or borrowed for the aggregate's lifetime.
    pub fn new(filters: Vec<Box<dyn SamRecordFilter + 'a>>) -> Self {
        Self { filters }
    }

    pub fn filtersMut(&mut self) -> &mut Vec<Box<dyn SamRecordFilter + 'a>> {
        &mut self.filters
    }
}

impl SamRecordFilter for AggregateFilter<'_> {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        for filter in &mut self.filters {
            if filter.filterOut(record)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn filterOutMut(&mut self, record: &mut SAMRecord) -> Result<bool, SAMRecordError> {
        for filter in &mut self.filters {
            if filter.filterOutMut(record)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        for filter in &mut self.filters {
            if filter.filterOutPair(first, second)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
