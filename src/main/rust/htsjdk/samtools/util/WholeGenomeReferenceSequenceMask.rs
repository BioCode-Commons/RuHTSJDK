/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! All loci through the end of each sequence in a SAM dictionary.
#![allow(non_snake_case)]

use super::super::{SAMFileHeader, SAMSequenceDictionary};
use super::ReferenceSequenceMask;

#[derive(Clone, Copy, Debug)]
pub struct WholeGenomeReferenceSequenceMask<'a> {
    dictionary: &'a SAMSequenceDictionary,
}
impl<'a> WholeGenomeReferenceSequenceMask<'a> {
    /// Resolve sequence indices against this header's dictionary.
    pub fn fromHeader(header: &'a SAMFileHeader) -> Self {
        Self::new(header.getSequenceDictionary())
    }
    /// Borrow the sequence dictionary used by the source SAM header.
    pub fn new(dictionary: &'a SAMSequenceDictionary) -> Self {
        Self { dictionary }
    }
    /// HTSJDK checks only the upper bound on position.
    pub fn get(&self, sequence_index: i32, position: i32) -> Result<bool, String> {
        if sequence_index < 0 {
            return Err(format!("Negative sequence index {sequence_index}"));
        }
        Ok(self
            .dictionary
            .getSequenceByIndex(sequence_index)
            .is_some_and(|r| position <= r.getSequenceLength()))
    }
    /// Checks position + 1 even if the current position is already set.
    pub fn nextPosition(&self, sequence_index: i32, position: i32) -> Result<i32, String> {
        let next = position.wrapping_add(1);
        Ok(if self.get(sequence_index, next)? {
            next
        } else {
            -1
        })
    }
    pub fn getMaxSequenceIndex(&self) -> i32 {
        self.dictionary.size() - 1
    }
    pub fn getMaxPosition(&self) -> Result<i32, &'static str> {
        self.dictionary.getSequenceByIndex(self.getMaxSequenceIndex()).map(|r|r.getSequenceLength())
        .ok_or("Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because \"lastSequenceRecord\" is null")
    }
}
impl ReferenceSequenceMask for WholeGenomeReferenceSequenceMask<'_> {
    fn get(&self, sequence_index: i32, position: i32) -> Result<bool, String> {
        Self::get(self, sequence_index, position)
    }
    fn nextPosition(&self, sequence_index: i32, position: i32) -> Result<i32, String> {
        Self::nextPosition(self, sequence_index, position)
    }
    fn getMaxSequenceIndex(&self) -> i32 {
        Self::getMaxSequenceIndex(self)
    }
    fn getMaxPosition(&self) -> Result<i32, &'static str> {
        Self::getMaxPosition(self)
    }
}
