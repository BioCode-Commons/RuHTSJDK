/*
 * The MIT License
 *
 * Copyright (c) 2015 The Broad Institute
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

//! Select reads with one or two soft-clip runs and too few unclipped bases.
#![allow(non_snake_case)]

use super::super::{CigarOperator, SAMException, SAMRecord, SAMRecordError};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy)]
pub struct OverclippedReadFilter {
    unclippedBasesThreshold: i32,
    filterSingleEndClips: bool,
}
impl OverclippedReadFilter {
    pub fn new(
        unclippedBasesThreshold: i32,
        filterSingleEndClips: bool,
    ) -> Result<Self, SAMException> {
        if unclippedBasesThreshold < 0 {
            return Err(SAMException::withMessage(
                "unclippedBasesThreshold must be non-negative",
            ));
        }
        Ok(Self {
            unclippedBasesThreshold,
            filterSingleEndClips,
        })
    }
}
impl SamRecordFilter for OverclippedReadFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        let cigar=record.getCigarOrNull()?.ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.Cigar.getCigarElements()\" because the return value of \"htsjdk.samtools.SAMRecord.getCigar()\" is null".into()
        ))?;
        let mut aligned_length = 0_i32;
        let mut clip_blocks = 0;
        let mut previous_soft = false;
        for element in cigar.getCigarElements() {
            let op = element.getOperator();
            let soft = op == CigarOperator::S;
            if soft {
                // Consecutive soft clips form a single block.
                if !previous_soft {
                    clip_blocks += 1;
                }
            } else if op.consumesReadBases() {
                aligned_length = aligned_length.wrapping_add(element.getLength());
            }
            previous_soft = soft;
        }
        let min_blocks = if self.filterSingleEndClips { 1 } else { 2 };
        Ok(aligned_length < self.unclippedBasesThreshold && clip_blocks >= min_blocks)
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? || self.filterOut(second)?)
    }
}
