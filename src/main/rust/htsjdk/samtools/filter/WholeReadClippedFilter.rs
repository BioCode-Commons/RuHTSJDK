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

//! Interpret the reserved XT attribute as a one-based clipping position.
#![allow(non_snake_case)]

use super::super::{ReservedTagConstants, SAMRecord, SAMRecordError, SAMTagValue};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy, Default)]
pub struct WholeReadClippedFilter;
impl WholeReadClippedFilter {
    pub const fn new() -> Self {
        Self
    }
}
impl SamRecordFilter for WholeReadClippedFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        // The Java filter casts XT to Integer directly. Numeric coercion
        // via getIntegerAttribute would also accept other Number subclasses.
        match record.getAttribute(ReservedTagConstants::XT)? {
            None => Ok(false),
            Some(SAMTagValue::Integer(position)) => Ok(*position == 1),
            Some(other) => {
                let class = other.className();
                Err(SAMRecordError::ClassCast(format!(
                    "class {class} cannot be cast to class java.lang.Integer ({class} and java.lang.Integer are in module java.base of loader 'bootstrap')"
                )))
            }
        }
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? || self.filterOut(second)?)
    }
}
