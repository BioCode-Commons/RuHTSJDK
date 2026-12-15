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

//! Exclude records that carry the duplicate flag.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy, Default)]
pub struct DuplicateReadFilter;
impl DuplicateReadFilter {
    pub const fn new() -> Self {
        Self
    }
}
impl SamRecordFilter for DuplicateReadFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        Ok(record.getDuplicateReadFlag())
    }

    /// HTSJDK deliberately leaves the two-record overload unsupported.
    fn filterOutPair(
        &mut self,
        _first: &SAMRecord,
        _second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Err(SAMRecordError::UnsupportedOperation(
            "Paired DuplicateReadFilter filter not implemented!".into(),
        ))
    }
}
