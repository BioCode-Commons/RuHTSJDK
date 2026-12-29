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

//! Predicates for excluding individual records or a complete read pair.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError};

/// A true result discards the input. The pair overload is a separate
/// operation because a filter can define its own pair selection rule.
/// Mutable receivers allow implementations to maintain a position in a
/// sorted interval list while scanning a stream of records.
pub trait SamRecordFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError>;
    /// Test a record that the filter may change. In HTSJDK every filter can
    /// change the record. Only the script filter makes use of that.
    fn filterOutMut(&mut self, record: &mut SAMRecord) -> Result<bool, SAMRecordError> {
        self.filterOut(record)
    }
    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError>;
}

impl<F: SamRecordFilter + ?Sized> SamRecordFilter for &mut F {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        (**self).filterOut(record)
    }
    fn filterOutMut(&mut self, record: &mut SAMRecord) -> Result<bool, SAMRecordError> {
        (**self).filterOutMut(record)
    }
    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        (**self).filterOutPair(first, second)
    }
}

impl<F: SamRecordFilter + ?Sized> SamRecordFilter for Box<F> {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        (**self).filterOut(record)
    }
    fn filterOutMut(&mut self, record: &mut SAMRecord) -> Result<bool, SAMRecordError> {
        (**self).filterOutMut(record)
    }
    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        (**self).filterOutPair(first, second)
    }
}
