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

//! Dictionary order followed by alignment position. Unplaced reads sort last.
#![allow(non_snake_case)]

use super::{SAMRecord, SAMRecordComparator, SAMRecordError, SAMRecordQueryNameComparator};

#[derive(Clone, Copy, Debug, Default)]
pub struct SAMRecordCoordinateComparator;

impl SAMRecordCoordinateComparator {
    pub const fn new() -> Self {
        Self
    }

    pub(super) fn compare_positions(a: (i32, i32), b: (i32, i32)) -> i32 {
        match (a.0, b.0) {
            (-1, -1) => 0,
            (-1, _) => 1,
            (_, -1) => -1,
            (l, r) if l != r => l.wrapping_sub(r),
            _ => a.1.wrapping_sub(b.1),
        }
    }
}

impl SAMRecordComparator for SAMRecordCoordinateComparator {
    fn fileOrderCompare(&self, a: &SAMRecord, b: &SAMRecord) -> Result<i32, SAMRecordError> {
        if a.getHeader().is_none() || b.getHeader().is_none() {
            return Err(SAMRecordError::IllegalArgument(
                "Records must have non-null SAMFileHeaders to be compared".into(),
            ));
        }
        Ok(Self::compare_positions(
            (a.getReferenceIndex()?, a.getAlignmentStart()),
            (b.getReferenceIndex()?, b.getAlignmentStart()),
        ))
    }

    fn compare(&self, a: &SAMRecord, b: &SAMRecord) -> Result<i32, SAMRecordError> {
        let cmp = self.fileOrderCompare(a, b)?;
        if cmp != 0 {
            return Ok(cmp);
        }
        let strand = a
            .getReadNegativeStrandFlag()
            .cmp(&b.getReadNegativeStrandFlag());
        if !strand.is_eq() {
            return Ok(strand as i32);
        }
        if a.tryGetReadName()?.is_none() {
            return Err(SAMRecordError::NullPointer("Cannot invoke \"String.compareTo(String)\" because the return value of \"htsjdk.samtools.SAMRecord.getReadName()\" is null".into()));
        }
        let cmp = SAMRecordQueryNameComparator.fileOrderCompare(a, b)?;
        if cmp != 0 {
            return Ok(cmp);
        }
        let cmp = a
            .getFlags()
            .cmp(&b.getFlags())
            .then(a.getMappingQuality().cmp(&b.getMappingQuality()));
        if !cmp.is_eq() {
            return Ok(cmp as i32);
        }
        Ok(a.getMateReferenceIndex()?
            .cmp(&b.getMateReferenceIndex()?)
            .then(a.getMateAlignmentStart().cmp(&b.getMateAlignmentStart()))
            .then(a.getInferredInsertSize().cmp(&b.getInferredInsertSize())) as i32)
    }
}
