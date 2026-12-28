/*
 * The MIT License
 *
 * Copyright (c) 2019 Nils Homer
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

#![allow(non_snake_case)]
//! Interval ordering by dictionary index, coordinates, strand and name.

use super::super::{SAMFileHeader, SAMSequenceDictionary};
use super::{Interval, JavaComparable};

#[derive(Clone, Copy, Debug)]
pub struct IntervalCoordinateComparator<'a> {
    dictionary: &'a SAMSequenceDictionary,
}
impl<'a> IntervalCoordinateComparator<'a> {
    /// Resolve sequence indices against this header's dictionary.
    pub fn fromHeader(header: &'a SAMFileHeader) -> Self {
        Self::new(header.getSequenceDictionary())
    }
    /// Borrow the sequence dictionary used by the source SAM header.
    pub fn new(dictionary: &'a SAMSequenceDictionary) -> Self {
        Self { dictionary }
    }
    /// Return the full signed Java comparator result, including i32 overflow.
    pub fn compare(&self, left: &Interval, right: &Interval) -> i32 {
        // Equal spellings always resolve to the same index, including absent names.
        // Different spellings can be aliases, so keep the dictionary comparison.
        if left.getContig() != right.getContig() {
            let i = self.dictionary.getSequenceIndex(left.getContig());
            let j = self.dictionary.getSequenceIndex(right.getContig());
            let delta = i.wrapping_sub(j);
            if delta != 0 {
                return delta;
            }
        }
        for delta in [
            left.getStart().wrapping_sub(right.getStart()),
            left.getEnd().wrapping_sub(right.getEnd()),
            left.isNegativeStrand().cmp(&right.isNegativeStrand()) as i32,
        ] {
            if delta != 0 {
                return delta;
            }
        }
        match (left.getName(), right.getName()) {
            (None, None) => 0,
            (Some(_), None) => 1,
            (None, Some(_)) => -1,
            (Some(a), Some(b)) => a.javaCompareTo(b),
        }
    }
}
