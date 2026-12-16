/*
 * The MIT License
 *
 * Copyright (c) 2019 The Broad Institute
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

//! Match a single reference and alignment start in coordinate-sorted records.
#![allow(non_snake_case)]

use super::{
    BAMIteratorFilter, BAMRecord, BAMRecordError, FilteringIteratorState, SAMRecord, SAMRecordError,
};

#[derive(Clone, Copy, Debug)]
pub struct BAMStartingAtIteratorFilter {
    reference: i32,
    start: i32,
}
impl BAMStartingAtIteratorFilter {
    pub fn new(referenceIndex: i32, start: i32) -> Self {
        Self {
            reference: referenceIndex,
            start,
        }
    }
    fn at(&self, reference: i32, start: i32) -> FilteringIteratorState {
        use FilteringIteratorState::*;
        if reference < 0 || reference > self.reference {
            STOP_ITERATION
        } else if reference < self.reference || start < self.start {
            CONTINUE_ITERATION
        } else if start == self.start {
            MATCHES_FILTER
        } else {
            STOP_ITERATION
        }
    }
}
impl BAMIteratorFilter for BAMStartingAtIteratorFilter {
    fn compareToFilter(
        &mut self,
        record: &SAMRecord,
    ) -> Result<FilteringIteratorState, SAMRecordError> {
        Ok(self.at(record.getReferenceIndex()?, record.getAlignmentStart()))
    }
    fn compareToBAMFilter(
        &mut self,
        record: &mut BAMRecord,
    ) -> Result<FilteringIteratorState, BAMRecordError> {
        Ok(self.at(record.getReferenceIndex()?, record.getAlignmentStart()))
    }
}
