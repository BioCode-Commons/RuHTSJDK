/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! An input record and the ordinal used to restore its original order.
#![allow(non_snake_case)]

use super::super::SAMRecord;

/// The result handler supplies the abstract setResultState implementation.
/// It can inspect the current ordinal and update the attached record.
pub struct SamRecordWithOrdinal<F> {
    record: Option<SAMRecord>,
    ordinal: i64,
    apply: F,
}
impl<F: FnMut(Option<&mut SAMRecord>, i64, bool)> SamRecordWithOrdinal<F> {
    pub fn new(apply: F) -> Self {
        Self::withRecord(None, -1, apply)
    }
    pub fn withRecord(record: impl Into<Option<SAMRecord>>, ordinal: i64, apply: F) -> Self {
        Self {
            record: record.into(),
            ordinal,
            apply,
        }
    }
    pub fn getRecord(&self) -> Option<&SAMRecord> {
        self.record.as_ref()
    }
    pub fn getRecordMut(&mut self) -> Option<&mut SAMRecord> {
        self.record.as_mut()
    }
    pub fn setRecord(&mut self, record: impl Into<Option<SAMRecord>>) {
        self.record = record.into();
    }
    pub fn takeRecord(&mut self) -> Option<SAMRecord> {
        self.record.take()
    }
    pub fn getRecordOrdinal(&self) -> i64 {
        self.ordinal
    }
    pub fn setRecordOrdinal(&mut self, ordinal: i64) {
        self.ordinal = ordinal;
    }
    pub fn setResultState(&mut self, resultState: bool) {
        (self.apply)(self.record.as_mut(), self.ordinal, resultState);
    }
}
