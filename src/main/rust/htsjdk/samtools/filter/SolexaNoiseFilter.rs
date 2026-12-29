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

//! Exclude reads consisting entirely of adenines and no-calls.
#![allow(non_snake_case)]

use super::super::{util::SequenceUtil, SAMRecord, SAMRecordError};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy, Default)]
pub struct SolexaNoiseFilter;
impl SolexaNoiseFilter {
    pub const fn new() -> Self {
        Self
    }
}
impl SamRecordFilter for SolexaNoiseFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        let bases = record.tryGetReadBases()?.ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot read the array length because \"<local3>\" is null".into(),
            )
        })?;
        Ok(bases
            .iter()
            .all(|&base| matches!(base, b'A' | b'a') || SequenceUtil::isNoCall(base)))
    }

    /// A pair is discarded only when both reads meet the noise criterion.
    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? && self.filterOut(second)?)
    }
}
