/*
 * The MIT License
 * <p/>
 * Copyright (c) 2014 The Broad Institute
 * <p/>
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 * <p/>
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 * <p/>
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Progress callbacks for alignment processing.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError};

pub trait ProgressLoggerInterface {
    fn recordPosition(&mut self, chrom: Option<&str>, position: i32) -> bool;
    /// An error if the name of the read cannot be read.
    fn record(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError>;
    /// Every record is visited even if an earlier one triggered a report.
    fn recordAll(&mut self, records: &[SAMRecord]) -> Result<bool, SAMRecordError> {
        let mut triggered = false;
        for record in records {
            triggered |= self.record(record)?;
        }
        Ok(triggered)
    }
    fn reset(&mut self) {}
}
