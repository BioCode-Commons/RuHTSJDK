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

//! Reference fragment cache used while reading CRAM records.
//! A cache hit requires an exact start and length, including for truncated fragments.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::{
    cram::{
        r#ref::{CRAMReferenceSource, ReferenceBases, ReferenceContext},
        structure::AlignmentContext,
        thrown,
    },
    util::Log,
    SAMSequenceDictionary, SAMSequenceRecord,
};
use std::{collections::VecDeque, io};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn illegal(message: impl Into<String>) -> io::Error {
    thrown::argument(io::ErrorKind::InvalidData, message)
}

/// What a source has answered to a request, for a sequence or a part of it.
pub(super) type Answer = Result<Option<ReferenceBases>, String>;

fn whole_from(source: &mut dyn CRAMReferenceSource, record: &SAMSequenceRecord) -> Answer {
    let contig = source.getReferenceSnapshot(record)?;
    Ok(contig.map(|contig| ReferenceBases::lend(&contig, 0..contig.len())))
}

fn piece_from(
    source: &mut dyn CRAMReferenceSource,
    record: &SAMSequenceRecord,
    start: i32,
    length: i32,
) -> Answer {
    source.regionBases(record, start, length)
}
/// The reference, the start from zero and the length.
fn piece_of(context: &AlignmentContext) -> Result<(i32, i32, i32), String> {
    let reference = context.getReferenceContext();
    if !reference.isMappedSingleRef() {
        return Err("a mapped single reference alignment context is required".into());
    }
    let start = context.getAlignmentStart().wrapping_sub(1);
    let length = context.getAlignmentSpan();
    Ok((reference.getReferenceContextID(), start, length))
}

pub struct CRAMReferenceRegion<'a> {
    pub(in crate::htsjdk::samtools) ahead:
        Option<&'a mut crate::htsjdk::samtools::cram_ahead::Ahead>,
    source: &'a mut dyn CRAMReferenceSource,
    dictionary: &'a SAMSequenceDictionary,
    index: i32,
    record: Option<&'a SAMSequenceRecord>,
    bases: Option<ReferenceBases>,
    start: i32,
    length: i32,
}

/// Owned cache data retained between container reads. The sequence is
/// rebound against the same header when the iterator borrows it again.
#[derive(Clone)]
pub(crate) struct CRAMReferenceCache {
    index: i32,
    record_index: Option<i32>,
    bases: Option<ReferenceBases>,
    start: i32,
    length: i32,
}

impl<'a> CRAMReferenceRegion<'a> {
    pub const UNINITIALIZED_START: i32 = -1;
    pub const UNINITIALIZED_LENGTH: i32 = -1;
    pub fn new(
        source: &'a mut dyn CRAMReferenceSource,
        dictionary: &'a SAMSequenceDictionary,
    ) -> Self {
        Self {
            ahead: None,
            source,
            dictionary,
            index: ReferenceContext::UNINITIALIZED_REFERENCE_ID,
            record: None,
            bases: None,
            start: Self::UNINITIALIZED_START,
            length: Self::UNINITIALIZED_LENGTH,
        }
    }
    pub(crate) fn resume(
        source: &'a mut dyn CRAMReferenceSource,
        dictionary: &'a SAMSequenceDictionary,
        cache: Option<CRAMReferenceCache>,
    ) -> Self {
        let mut region = Self::new(source, dictionary);
        if let Some(cache) = cache {
            region.set_cache(cache);
        }
        region
    }
    pub(crate) fn into_cache(self) -> CRAMReferenceCache {
        self.cache()
    }
    pub(super) fn cache(&self) -> CRAMReferenceCache {
        CRAMReferenceCache {
            index: self.index,
            record_index: self.record.map(SAMSequenceRecord::getSequenceIndex),
            bases: self.bases.clone(),
            start: self.start,
            length: self.length,
        }
    }
    pub(super) fn set_cache(&mut self, cache: CRAMReferenceCache) {
        let record = cache.record_index;
        self.record = record.and_then(|id| self.dictionary.getSequenceByIndex(id));
        self.index = cache.index;
        self.bases = cache.bases;
        self.start = cache.start;
        self.length = cache.length;
    }
    // Equivalence: EQH-CRAM-AHEAD
    pub(in crate::htsjdk::samtools) fn snapshot(&self) -> Option<&ReferenceBases> {
        self.bases.as_ref()
    }
    // Equivalence: EQH-CRAM-VIEW
    /// The digests ahead can use a lent contig only as long as this region has it.
    fn tell_ahead(&mut self) {
        if let Some(ahead) = &mut self.ahead {
            ahead.region_has(self.bases.as_ref());
        }
    }
    pub fn getCurrentReferenceBases(&self) -> Option<&[u8]> {
        self.bases.as_deref()
    }
    pub fn getCurrentReferenceBasesMut(&mut self) -> Option<&mut [u8]> {
        self.bases.as_mut().map(ReferenceBases::to_mut)
    }
    pub fn getReferenceIndex(&self) -> i32 {
        self.index
    }
    pub fn getRegionStart(&self) -> i32 {
        self.start
    }
    pub fn getRegionLength(&self) -> i32 {
        self.length
    }
    pub fn getFullContigLength(&self) -> i32 {
        self.record.map_or(-1, SAMSequenceRecord::getSequenceLength)
    }
    fn sequence(&self, index: i32) -> io::Result<&'a SAMSequenceRecord> {
        self.dictionary
            .getSequenceByIndex(index)
            .ok_or_else(|| illegal(format!("Reference sequence index {index} not found")))
    }
    fn set_current(&mut self, index: i32) -> io::Result<()> {
        // Java sets the index before the dictionary lookup, even when lookup fails.
        self.index = index;
        self.record = Some(self.sequence(index)?);
        Ok(())
    }
    pub fn fetchReferenceBases(&mut self, index: i32) -> Result<(), String> {
        self.fetchSequence(index).map_err(|e| e.to_string())
    }

    // Equivalence: EQH-CRAM-REFERENCE
    pub(crate) fn fetchSequence(&mut self, index: i32) -> io::Result<()> {
        self.fetch(index, whole_from)
    }
    // Equivalence: EQH-CRAM-POOL
    /// `fetchSequence`, but the answers that are known already come first.
    pub(super) fn repeat(&mut self, index: i32, known: &mut VecDeque<Answer>) -> io::Result<()> {
        self.fetch(index, |source, record| {
            let answer = known.pop_front();
            answer.unwrap_or_else(|| whole_from(source, record))
        })
    }
    // Equivalence: EQH-CRAM-POOL, EQH-CRAM-PIECES
    /// `fetchSequence` for a pool, which keeps the answer. None if the factory has to make the
    /// container: there is no sequence, or the source prefers pieces.
    pub(super) fn ask(&mut self, index: i32, asked: &mut Vec<Answer>) -> Option<ReferenceBases> {
        if !self.has_sequence(index) && self.source.prefersPieces(self.sequence(index).ok()?) {
            return None;
        }
        let fetched = self.fetch(index, |source, record| {
            let answer = whole_from(source, record);
            asked.push(answer.clone());
            answer
        });
        fetched.ok()?;
        self.bases.clone()
    }
    /// Whether the last request was for this whole sequence.
    fn has_sequence(&self, index: i32) -> bool {
        index == self.index && self.start == 0 && self.length == self.getFullContigLength()
    }
    fn fetch(
        &mut self,
        index: i32,
        ask: impl FnOnce(&mut dyn CRAMReferenceSource, &SAMSequenceRecord) -> Answer,
    ) -> io::Result<()> {
        if index < 0 {
            return Err(illegal("reference index must be >= 0"));
        }
        let record = self.sequence(index)?;
        if index != self.index || self.start != 0 || self.length != record.getSequenceLength() {
            self.set_current(index)?;
            self.bases =
                ask(self.source, record).map_err(|message| self.source.regionError(message))?;
            if self.bases.is_none() {
                return Err(illegal(format!(
                    "A reference must be supplied (reference sequence {record} not found)."
                )));
            }
            self.start = 0;
            self.length = record.getSequenceLength();
        }
        Ok(())
    }
    // Equivalence: EQH-CRAM-PIECES
    /// A window is used only for this conversion. It must never satisfy a
    /// whole-sequence request or an exact-region hit for the following slice.
    pub(super) fn record_bases(
        &mut self,
        index: i32,
        sam: &crate::htsjdk::samtools::SAMRecord,
    ) -> Option<Vec<u8>> {
        if self.has_sequence(index) {
            return None;
        }
        let bases = self.source.recordBases(self.sequence(index).ok()?, sam)?;
        self.index = ReferenceContext::UNINITIALIZED_REFERENCE_ID;
        self.record = None;
        self.bases = None;
        self.start = Self::UNINITIALIZED_START;
        self.length = Self::UNINITIALIZED_LENGTH;
        Some(bases)
    }
    pub fn fetchReferenceBasesByRegion(
        &mut self,
        index: i32,
        start: i32,
        length: i32,
    ) -> Result<(), String> {
        self.fetchReferenceBasesByRegionWithWarning(index, start, length, |message| {
            Log::getInstance("CRAMReferenceRegion").warn([message])
        })
    }
    /// Supply a warning callback when integrating a native logging policy.
    pub fn fetchReferenceBasesByRegionWithWarning(
        &mut self,
        index: i32,
        start: i32,
        length: i32,
        warn: impl FnOnce(&str),
    ) -> Result<(), String> {
        self.fetchRegion(index, start, length, warn)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn fetchRegion(
        &mut self,
        index: i32,
        start: i32,
        length: i32,
        warn: impl FnOnce(&str),
    ) -> io::Result<()> {
        self.fetch_piece((index, start, length), piece_from, warn)
    }
    fn fetch_piece(
        &mut self,
        (index, start, length): (i32, i32, i32),
        ask: impl FnOnce(&mut dyn CRAMReferenceSource, &SAMSequenceRecord, i32, i32) -> Answer,
        warn: impl FnOnce(&str),
    ) -> io::Result<()> {
        if index < 0 {
            return Err(illegal("reference index must be non-negative"));
        }
        if start < 0 {
            return Err(illegal("start must be >= 0"));
        }
        if index == self.index && start == self.start && length == self.length {
            return Ok(());
        }
        if index != self.index {
            self.set_current(index)?;
        }
        let record=self.record.ok_or_else(|| thrown::null_pointer(io::ErrorKind::InvalidData, "Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because \"this.sequenceRecord\" is null"))?;
        let name = record.getSequenceName().unwrap_or("null");
        if start >= record.getSequenceLength() {
            return Err(illegal(format!(
                "Requested start {start} is beyond the sequence length {name}"
            )));
        }
        self.bases = ask(self.source, record, start, length)
            .map_err(|message| self.source.regionError(message))?;
        self.tell_ahead();
        let bases = self.bases.as_deref().ok_or_else(|| {
            illegal(format!(
                "Failure getting reference bases for sequence {name}"
            ))
        })?;
        let n = bases.len() as i32;
        if n < length {
            warn(&format!("The bases of length {n} returned by the reference source do not satisfy the requested fragment length {}",start.wrapping_add(length)));
        }
        self.start = start;
        self.length = length.min(n);
        Ok(())
    }
    pub fn fetchReferenceBasesByAlignmentContext(
        &mut self,
        context: &AlignmentContext,
    ) -> Result<(), String> {
        let (index, start, length) = piece_of(context)?;
        self.fetchReferenceBasesByRegion(index, start, length)
    }
    // Equivalence: EQH-CRAM-POOL
    /// `fetchReferenceBasesByAlignmentContext`, but the answers that are known already come first.
    pub(super) fn repeat_piece(
        &mut self,
        context: &AlignmentContext,
        known: &mut VecDeque<Answer>,
    ) -> io::Result<()> {
        let ask = |source: &mut dyn CRAMReferenceSource, record: &_, start, length| {
            let answer = known.pop_front();
            answer.unwrap_or_else(|| piece_from(source, record, start, length))
        };
        self.fetch_piece(piece_of(context).map_err(invalid)?, ask, |message| {
            Log::getInstance("CRAMReferenceRegion").warn([message])
        })
    }
    // Equivalence: EQH-CRAM-POOL
    /// `fetchReferenceBasesByAlignmentContext` for a pool, which keeps the answer. None if there
    /// are not all bases. Then the factory makes the container, and it gives the warning.
    pub(super) fn ask_piece(
        &mut self,
        context: &AlignmentContext,
        asked: &mut Vec<Answer>,
    ) -> Option<ReferenceBases> {
        let ask = |source: &mut dyn CRAMReferenceSource, record: &_, start, length| {
            let answer = piece_from(source, record, start, length);
            asked.push(answer.clone());
            answer
        };
        let (index, start, length) = piece_of(context).ok()?;
        self.fetch_piece((index, start, length), ask, |_| ()).ok()?;
        self.bases
            .clone()
            .filter(|bases| bases.len() as i64 >= i64::from(length))
    }
    pub fn setEmbeddedReferenceBases(
        &mut self,
        bases: impl Into<Option<Vec<u8>>>,
        index: i32,
        start: i32,
    ) -> io::Result<()> {
        let bases = bases
            .into()
            .ok_or_else(|| illegal("embeddedReferenceBases cannot be null."))?;
        self.set_current(index)?;
        self.start = start;
        self.length = bases.len() as i32;
        self.bases = Some(bases.into());
        self.tell_ahead();
        Ok(())
    }
}
