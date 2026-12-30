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

//! Per-base pileups, with optional insertions and deletions and signed
//! quality thresholds matching HTSJDK.
#![allow(non_snake_case)]

use super::super::{CigarOperator, SAMRecord, SAMRecordError, SAMSequenceRecord};
use super::{
    abstract_locus_iterator::{starts_with_insertion, Accumulation, LocusModel, Targets},
    AbstractLocusInfo, AbstractLocusIterator, AbstractRecordAndOffset, AlignmentType, Locatable,
    Locus, LocusIteratorError,
};
use std::{
    fmt,
    ops::{Deref, DerefMut},
    sync::Arc,
};

/// Java SamLocusIterator, specialized for individual reference bases.
pub type SamLocusIterator<'a, 'input> = AbstractLocusIterator<'a, 'input, LocusInfo>;

/// SamLocusIterator.RecordAndOffset uses a zero-based offset in a shared read.
#[derive(Clone, Debug)]
pub struct RecordAndOffset(AbstractRecordAndOffset);
impl RecordAndOffset {
    pub fn new(record: impl Into<Arc<SAMRecord>>, offset: i32) -> Self {
        Self(AbstractRecordAndOffset::new(record, offset))
    }
    pub fn withAlignmentType(
        record: impl Into<Arc<SAMRecord>>,
        offset: i32,
        alignmentType: AlignmentType,
    ) -> Self {
        Self(AbstractRecordAndOffset::withAlignmentType(
            record,
            offset,
            alignmentType,
        ))
    }
    pub fn validateOffset(&self, offset: i32, array: &[u8]) -> Result<(), String> {
        self.0.validate_for(offset, array, "RecordAndOffset")
    }
}
impl Deref for RecordAndOffset {
    type Target = AbstractRecordAndOffset;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// SamLocusIterator.LocusInfo keeps deletions separate from aligned bases.
/// Deletions contribute to size. Insertions only affect isEmpty.
#[derive(Clone, Debug)]
pub struct LocusInfo {
    base: AbstractLocusInfo<RecordAndOffset>,
    deleted: Vec<RecordAndOffset>,
    inserted: Vec<RecordAndOffset>,
}
impl LocusInfo {
    pub fn new(referenceSequence: impl Into<Arc<SAMSequenceRecord>>, position: i32) -> Self {
        Self {
            base: AbstractLocusInfo::new(referenceSequence, position),
            deleted: Vec::new(),
            inserted: Vec::new(),
        }
    }
    pub fn addDeleted(&mut self, read: impl Into<Arc<SAMRecord>>, previousPosition: i32) {
        self.deleted.push(RecordAndOffset::withAlignmentType(
            read,
            previousPosition,
            AlignmentType::Deletion,
        ));
    }
    pub fn addInserted(&mut self, read: impl Into<Arc<SAMRecord>>, firstPosition: i32) {
        self.inserted.push(RecordAndOffset::withAlignmentType(
            read,
            firstPosition,
            AlignmentType::Insertion,
        ));
    }
    pub fn getDeletedInRecord(&self) -> &[RecordAndOffset] {
        &self.deleted
    }
    pub fn getInsertedInRecord(&self) -> &[RecordAndOffset] {
        &self.inserted
    }
    pub fn size(&self) -> i32 {
        self.base.size().wrapping_add(self.deleted.len() as i32)
    }
    pub fn isEmpty(&self) -> bool {
        self.base.isEmpty() && self.deleted.is_empty() && self.inserted.is_empty()
    }
}
impl Deref for LocusInfo {
    type Target = AbstractLocusInfo<RecordAndOffset>;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl DerefMut for LocusInfo {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.base
    }
}
impl Locus for LocusInfo {
    fn getSequenceIndex(&self) -> i32 {
        self.base.getSequenceIndex()
    }
    fn getPosition(&self) -> i32 {
        self.base.getPosition()
    }
}
impl Locatable for LocusInfo {
    fn getContig(&self) -> Option<&str> {
        self.base.getContig()
    }
    fn getStart(&self) -> i32 {
        self.base.getStart()
    }
    fn getEnd(&self) -> i32 {
        self.base.getEnd()
    }
}
impl fmt::Display for LocusInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.base, f)
    }
}

fn passes(qualities: Option<&[u8]>, offset: i32, minimum: i32) -> Result<bool, SAMRecordError> {
    if minimum == 0 {
        return Ok(true);
    }
    let scores = qualities.ok_or_else(|| {
        SAMRecordError::NullPointer(
            "Cannot read the array length because \"baseQualities\" is null".into(),
        )
    })?;
    if scores.is_empty() {
        return Ok(true);
    }
    let q = scores.get(offset as usize).ok_or_else(|| {
        SAMRecordError::Index(format!(
            "Index {offset} out of bounds for length {}",
            scores.len()
        ))
    })?;
    Ok(i32::from(*q as i8) >= minimum)
}

impl LocusModel for LocusInfo {
    const NAME: &'static str = "SamLocusIterator";
    const EDGE: bool = false;
    fn new_locus(sequence: Arc<SAMSequenceRecord>, position: i32) -> Self {
        Self::new(sequence, position)
    }
    fn matching_depth(&self) -> i32 {
        self.base.size()
    }
    type Entry = RecordAndOffset;
    fn createRecordAndOffset(
        record: &Arc<SAMRecord>,
        read_offset: i32,
        _: i32,
        _: i32,
    ) -> Result<Self::Entry, LocusIteratorError> {
        Ok(RecordAndOffset::new(record.clone(), read_offset))
    }
    fn accumulate(
        span: &mut Accumulation<Self>,
        _: &mut Targets,
        reference: Arc<SAMSequenceRecord>,
        record: &Arc<SAMRecord>,
        quality: i32,
        indels: bool,
    ) -> Result<(), LocusIteratorError> {
        let start = record.getAlignmentStart();
        let end = record.getAlignmentEnd()?;
        let prepend = indels
            && starts_with_insertion(record.getCigar()?)
            && span.first().is_none_or(|pos| pos == start);
        let first = if prepend {
            start.wrapping_sub(1)
        } else {
            start
        };
        span.extend(reference, first, end, prepend);
        let scores = if quality == 0 {
            None
        } else {
            record.tryGetBaseQualities()?
        };
        for block in record.getAlignmentBlocks()? {
            for i in 0..block.getLength() {
                let offset = block.getReadStart().wrapping_add(i).wrapping_sub(1);
                if passes(scores, offset, quality)? {
                    span.at(block.getReferenceStart().wrapping_add(i))?
                        .add(Self::createRecordAndOffset(record, offset, 1, -1)?);
                }
            }
        }
        if indels {
            Self::accumulateIndels(span, record, quality, scores)?;
        }
        Ok(())
    }
    fn accumulateIndels(
        span: &mut Accumulation<Self>,
        record: &Arc<SAMRecord>,
        quality: i32,
        scores: Option<&[u8]>,
    ) -> Result<(), LocusIteratorError> {
        let start = record.getAlignmentStart();
        if span.first().is_none() {
            return Err(LocusIteratorError::Index(
                "Index 0 out of bounds for length 0".into(),
            ));
        }
        let mut read = 0_i32;
        let mut position = start;
        for element in record.getCigar()?.getCigarElements() {
            let op = element.getOperator();
            let len = element.getLength();
            match op {
                CigarOperator::I => {
                    if passes(scores, read, quality)? {
                        span.at(position.wrapping_sub(1))?
                            .addInserted(record.clone(), read);
                    }
                }
                CigarOperator::D => {
                    for i in 0..len {
                        span.at(position.wrapping_add(i))?
                            .addDeleted(record.clone(), read.wrapping_sub(1));
                    }
                }
                _ => (),
            }
            // An insertion consumes read bases even when it fails the cutoff.
            if op.consumesReadBases() {
                read = read.wrapping_add(len);
            }
            if op.consumesReferenceBases() {
                position = position.wrapping_add(len);
            }
        }
        Ok(())
    }
}
