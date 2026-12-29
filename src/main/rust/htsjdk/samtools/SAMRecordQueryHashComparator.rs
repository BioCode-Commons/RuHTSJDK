/*
 * The MIT License
 *
 * Copyright (c) 2015 Tim Fennell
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

//! Query hash order with the query name comparator resolving collisions.
#![allow(non_snake_case)]

use super::{
    util::Murmur3, SAMRecord, SAMRecordComparator, SAMRecordError, SAMRecordQueryNameComparator,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct SAMRecordQueryHashComparator;

impl SAMRecordQueryHashComparator {
    pub const fn new() -> Self {
        Self
    }

    fn compareHashes(a: &SAMRecord, b: &SAMRecord) -> Result<i32, SAMRecordError> {
        let hash = |r: &SAMRecord| {
            r.tryGetReadName()?.map(|q| Murmur3::new(42).hashUnencodedChars(q))
            .ok_or_else(||SAMRecordError::NullPointer("Cannot invoke \"java.lang.CharSequence.length()\" because \"input\" is null".into()))
        };
        Ok(hash(a)?.cmp(&hash(b)?) as i32)
    }
}

impl SAMRecordComparator for SAMRecordQueryHashComparator {
    fn compare(&self, a: &SAMRecord, b: &SAMRecord) -> Result<i32, SAMRecordError> {
        let cmp = Self::compareHashes(a, b)?;
        if cmp == 0 {
            SAMRecordQueryNameComparator.compare(a, b)
        } else {
            Ok(cmp)
        }
    }
    fn fileOrderCompare(&self, a: &SAMRecord, b: &SAMRecord) -> Result<i32, SAMRecordError> {
        let cmp = Self::compareHashes(a, b)?;
        if cmp == 0 {
            SAMRecordQueryNameComparator.fileOrderCompare(a, b)
        } else {
            Ok(cmp)
        }
    }
}
