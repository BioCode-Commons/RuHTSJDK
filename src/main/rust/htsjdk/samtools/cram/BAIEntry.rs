/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! A reference-specific CRAM slice position used when constructing a BAI.
#![allow(non_snake_case)]
use super::{r#ref::ReferenceContext, structure::AlignmentSpan, CRAIEntry, CRAMException};

#[derive(Clone, Copy, Debug)]
pub struct BAIEntry {
    reference: ReferenceContext,
    alignment: AlignmentSpan,
    container: i64,
    slice: i64,
    landmark: i32,
}
impl BAIEntry {
    pub fn new(
        reference: ReferenceContext,
        alignment: AlignmentSpan,
        container: i64,
        slice: i64,
        landmark: i32,
    ) -> Result<Self, CRAMException> {
        if reference.isMultiRef() {
            return Err(CRAMException::withMessage(
                "Attempt to create BAI entry from a multi ref context",
            ));
        }
        let start = alignment.getAlignmentStart();
        let span = alignment.getAlignmentSpan();
        if reference.isUnmappedUnplaced() && (!matches!(start, 0 | -1) || !matches!(span, 0 | 1)) {
            return Err(CRAMException::withMessage(format!(
                "Attempt to create a bai entry for an unmapped slice with unexpected alignment start ({start}) or span ({span}) values"
            )));
        }
        Ok(Self {
            reference,
            alignment,
            container,
            slice,
            landmark,
        })
    }
    /// CRAI carries no mapped/unmapped counts or landmark index.
    pub fn fromCRAIEntry(entry: &CRAIEntry) -> Result<Self, CRAMException> {
        Self::new(
            ReferenceContext::new(entry.getSequenceId())?,
            AlignmentSpan::new(entry.getAlignmentStart(), entry.getAlignmentSpan(), 0, 0, 0),
            entry.getContainerStartByteOffset(),
            i64::from(entry.getSliceByteOffsetFromCompressionHeaderStart()),
            0,
        )
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        let key = |entry: &Self| {
            let unmapped = entry.reference.isUnmappedUnplaced();
            (
                unmapped,
                entry.reference.getReferenceContextID(),
                if unmapped {
                    0
                } else {
                    entry.getAlignmentStart()
                },
                entry.container,
                entry.slice,
            )
        };
        key(self).cmp(&key(other)) as i32
    }
    pub const fn getReferenceContext(&self) -> ReferenceContext {
        self.reference
    }
    pub const fn getAlignmentStart(&self) -> i32 {
        self.alignment.getAlignmentStart()
    }
    pub const fn getAlignmentSpan(&self) -> i32 {
        self.alignment.getAlignmentSpan()
    }
    pub const fn getMappedReadsCount(&self) -> i32 {
        self.alignment.getMappedCount()
    }
    pub const fn getUnmappedReadsCount(&self) -> i32 {
        self.alignment.getUnmappedCount()
    }
    pub const fn getUnmappedUnplacedReadsCount(&self) -> i32 {
        self.alignment.getUnmappedUnplacedCount()
    }
    pub const fn getContainerStartByteOffset(&self) -> i64 {
        self.container
    }
    pub const fn getSliceByteOffsetFromCompressionHeaderStart(&self) -> i64 {
        self.slice
    }
    pub const fn getLandmarkIndex(&self) -> i32 {
        self.landmark
    }
}
