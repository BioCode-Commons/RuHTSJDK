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

    /// Append the complete bytewise key for a conventional SAM query name
    /// comparison. A declined record requires the original comparator for
    /// the whole run, including malformed pairs or non-integer hit indices.
    pub fn appendSortKey(record: &SAMRecord, bytes: &mut Vec<u8>) -> bool {
        let Some(name) = record
            .getReadName()
            .filter(|s| s.is_ascii() && !s.as_bytes().contains(&0))
        else {
            return false;
        };
        let rank = if !record.getReadPairedFlag() {
            2
        } else {
            match (record.getFirstOfPairFlag(), record.getSecondOfPairFlag()) {
                (Ok(true), Ok(false)) => 0,
                (Ok(false), Ok(true)) => 1,
                _ => return false,
            }
        };
        let Some(hi) = record.projected_hit_index() else {
            return false;
        };
        let flags = (u8::from(record.getReadNegativeStrandFlag()) << 2)
            | (u8::from(record.isSecondaryAlignment()) << 1)
            | u8::from(record.getSupplementaryAlignmentFlag());
        bytes.extend_from_slice(name.as_bytes());
        // A zero terminator preserves proper prefixes. Missing HI values
        // sort before any present value, including the most negative i32.
        bytes.extend_from_slice(&[0, rank, flags]);
        if let Some(hi) = hi {
            bytes.extend_from_slice(&((hi as u32) ^ (1 << 31)).to_be_bytes());
        }
        true
    }

    pub fn compareReadNames(a: &str, b: &str) -> i32 {
        // Keep the exact Java difference for public comparator callers.
        if a == b {
            return 0;
        }
        if a.is_ascii() && b.is_ascii() {
            for (&x, &y) in a.as_bytes().iter().zip(b.as_bytes()) {
                if x != y {
                    return i32::from(x) - i32::from(y);
                }
            }
            return (a.len() as i32).wrapping_sub(b.len() as i32);
        }
        a.javaCompareTo(b)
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
