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
        r#ref::{CRAMReferenceSource, ReferenceContext},
        structure::AlignmentContext,
    },
    SAMSequenceDictionary, SAMSequenceRecord,
};

pub struct CRAMReferenceRegion<'a> {
    source: &'a mut dyn CRAMReferenceSource,
    dictionary: &'a SAMSequenceDictionary,
    index: i32,
    record: Option<&'a SAMSequenceRecord>,
    bases: Option<Vec<u8>>,
    start: i32,
    length: i32,
}

/// Owned cache data retained between container reads. The sequence is
/// rebound against the same header when the iterator borrows it again.
pub(crate) struct CRAMReferenceCache {
    index: i32,
    record_index: Option<i32>,
    bases: Option<Vec<u8>>,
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
        let Some(cache) = cache else {
            return Self::new(source, dictionary);
        };
        Self {
            source,
            dictionary,
            index: cache.index,
            record: cache
                .record_index
                .and_then(|id| dictionary.getSequenceByIndex(id)),
            bases: cache.bases,
            start: cache.start,
            length: cache.length,
        }
    }
    pub(crate) fn into_cache(self) -> CRAMReferenceCache {
        CRAMReferenceCache {
            index: self.index,
            record_index: self.record.map(SAMSequenceRecord::getSequenceIndex),
            bases: self.bases,
            start: self.start,
            length: self.length,
        }
    }
    pub fn getCurrentReferenceBases(&self) -> Option<&[u8]> {
        self.bases.as_deref()
    }
    pub fn getCurrentReferenceBasesMut(&mut self) -> Option<&mut [u8]> {
        self.bases.as_deref_mut()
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
    fn sequence(&self, index: i32) -> Result<&'a SAMSequenceRecord, String> {
        self.dictionary
            .getSequenceByIndex(index)
            .ok_or_else(|| format!("Reference sequence index {index} not found"))
    }
    fn set_current(&mut self, index: i32) -> Result<(), String> {
        // Java sets the index before the dictionary lookup, even when lookup fails.
        self.index = index;
        self.record = Some(self.sequence(index)?);
        Ok(())
    }
    pub fn fetchReferenceBases(&mut self, index: i32) -> Result<(), String> {
        if index < 0 {
            return Err("reference index must be >= 0".into());
        }
        let record = self.sequence(index)?;
        if index != self.index || self.start != 0 || self.length != record.getSequenceLength() {
            self.set_current(index)?;
            self.bases = self.source.getReferenceBases(record, true)?;
            if self.bases.is_none() {
                return Err(format!(
                    "A reference must be supplied (reference sequence {record} not found)."
                ));
            }
            self.start = 0;
            self.length = record.getSequenceLength();
        }
        Ok(())
    }
    pub fn fetchReferenceBasesByRegion(
        &mut self,
        index: i32,
        start: i32,
        length: i32,
    ) -> Result<(), String> {
        self.fetchReferenceBasesByRegionWithWarning(index, start, length, |s| eprintln!("{s}"))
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
    ) -> std::io::Result<()> {
        fn invalid(message: impl Into<String>) -> std::io::Error {
            std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
        }
        if index < 0 {
            return Err(invalid("reference index must be non-negative"));
        }
        if start < 0 {
            return Err(invalid("start must be >= 0"));
        }
        if index == self.index && start == self.start && length == self.length {
            return Ok(());
        }
        if index != self.index {
            self.set_current(index).map_err(invalid)?;
        }
        let record=self.record.ok_or("Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because \"this.sequenceRecord\" is null").map_err(invalid)?;
        let name = record.getSequenceName().unwrap_or("null");
        if start >= record.getSequenceLength() {
            return Err(invalid(format!(
                "Requested start {start} is beyond the sequence length {name}"
            )));
        }
        self.bases = self
            .source
            .getReferenceBasesByRegion(record, start, length)
            .map_err(|message| self.source.regionError(message))?;
        let bases = self.bases.as_deref().ok_or_else(|| {
            invalid(format!(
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
        let reference = context.getReferenceContext();
        if !reference.isMappedSingleRef() {
            return Err("a mapped single reference alignment context is required".into());
        }
        self.fetchReferenceBasesByRegion(
            reference.getReferenceContextID(),
            context.getAlignmentStart().wrapping_sub(1),
            context.getAlignmentSpan(),
        )
    }
    pub fn setEmbeddedReferenceBases(
        &mut self,
        bases: impl Into<Option<Vec<u8>>>,
        index: i32,
        start: i32,
    ) -> Result<(), String> {
        let bases = bases
            .into()
            .ok_or("embeddedReferenceBases cannot be null.")?;
        self.set_current(index)?;
        self.start = start;
        self.length = bases.len() as i32;
        self.bases = Some(bases);
        Ok(())
    }
}
