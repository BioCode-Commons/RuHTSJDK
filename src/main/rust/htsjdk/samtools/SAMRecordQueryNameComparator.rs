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

//! Name ordering, followed by pairing, strand, alignment type and hit index.
#![allow(non_snake_case)]

use super::{util::JavaComparable, SAMRecord, SAMRecordComparator, SAMRecordError, SAMTag};

#[derive(Clone, Copy, Debug, Default)]
pub struct SAMRecordQueryNameComparator;

impl SAMRecordQueryNameComparator {
    pub const fn new() -> Self {
        Self
    }

    pub fn compareReadNames(a: &str, b: &str) -> i32 {
        // Machine names often share long ASCII prefixes. Skip only
        // identical whole chunks on character boundaries, then let the
        // same comparator return the full signed difference.
        let mut offset = 0;
        for (x, y) in a
            .as_bytes()
            .chunks_exact(8)
            .zip(b.as_bytes().chunks_exact(8))
        {
            if x != y || !x.is_ascii() {
                break;
            }
            offset += 8;
        }
        a[offset..].javaCompareTo(&b[offset..])
    }
}

impl SAMRecordComparator for SAMRecordQueryNameComparator {
    fn compare(&self, a: &SAMRecord, b: &SAMRecord) -> Result<i32, SAMRecordError> {
        let cmp = self.fileOrderCompare(a, b)?;
        if cmp != 0 {
            return Ok(cmp);
        }
        match (a.getReadPairedFlag(), b.getReadPairedFlag()) {
            (true, false) => return Ok(-1),
            (false, true) => return Ok(1),
            (true, true) => {
                if a.getFirstOfPairFlag()? && b.getSecondOfPairFlag()? {
                    return Ok(-1);
                }
                if a.getSecondOfPairFlag()? && b.getFirstOfPairFlag()? {
                    return Ok(1);
                }
            }
            _ => (),
        }
        let cmp = a
            .getReadNegativeStrandFlag()
            .cmp(&b.getReadNegativeStrandFlag())
            .then(a.isSecondaryAlignment().cmp(&b.isSecondaryAlignment()))
            .then(
                a.getSupplementaryAlignmentFlag()
                    .cmp(&b.getSupplementaryAlignmentFlag()),
            );
        if !cmp.is_eq() {
            return Ok(cmp as i32);
        }
        Ok(a.getIntegerAttribute(SAMTag::HI)?
            .cmp(&b.getIntegerAttribute(SAMTag::HI)?) as i32)
    }

    fn fileOrderCompare(&self, a: &SAMRecord, b: &SAMRecord) -> Result<i32, SAMRecordError> {
        let lhs = a.getReadName().ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot invoke \"String.compareTo(String)\" because \"readName1\" is null".into(),
            )
        })?;
        let rhs = b.getReadName().ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot read field \"value\" because \"anotherString\" is null".into(),
            )
        })?;
        Ok(Self::compareReadNames(lhs, rhs))
    }
}
