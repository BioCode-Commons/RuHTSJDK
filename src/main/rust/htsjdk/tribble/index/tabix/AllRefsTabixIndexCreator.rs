/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! Dictionary-ordered Tabix creation for VCF partitions. References outside
//! the observed range are represented by null entries in the index.
#![allow(non_snake_case)]

use super::{
    tabix_index_creator::{invalid, PendingFeatures},
    TabixFormat, TabixIndex,
};
use crate::htsjdk::{
    samtools::{SAMSequenceDictionary, SAMSequenceRecord},
    tribble::{index::IndexCreator, Feature},
};
use std::io;

pub struct AllRefsTabixIndexCreator<'a> {
    dictionary: &'a SAMSequenceDictionary,
    format: TabixFormat,
    current: i32,
    // Borrow only the canonical key that the dictionary actually resolved.
    // The immutable dictionary also keeps the stored index stable.
    last_lookup: Option<(&'a str, i32)>,
    pending: PendingFeatures,
}

impl<'a> AllRefsTabixIndexCreator<'a> {
    pub fn new(dictionary: &'a SAMSequenceDictionary, format: TabixFormat) -> Self {
        Self {
            dictionary,
            format,
            current: -1,
            last_lookup: None,
            pending: PendingFeatures::default(),
        }
    }

    fn finalizeFeature(&mut self, end: i64) -> io::Result<()> {
        self.pending.finalize_feature(end)
    }

    fn advanceToReference(&mut self, reference: i32) -> io::Result<()> {
        self.pending.complete_reference();
        let record=self.dictionary.getSequenceByIndex(reference).ok_or_else(||invalid("Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because the return value of \"htsjdk.samtools.SAMSequenceDictionary.getSequence(int)\" is null"))?;
        self.pending
            .begin_reference(reference, record.getSequenceLength());
        self.current = reference;
        Ok(())
    }
}

impl IndexCreator for AllRefsTabixIndexCreator<'_> {
    type Output = TabixIndex;
    fn addFeature(&mut self, feature: &dyn Feature, file_position: i64) -> io::Result<()> {
        let name = feature.getContig();
        let reference = match (name, self.last_lookup) {
            (Some(query), Some((cached, index))) if query == cached => index,
            _ => match self.dictionary.getSequence(name) {
                Some(record) => {
                    let index = record.getSequenceIndex();
                    if let Some(canonical) = record.getSequenceName() {
                        if Some(canonical) == name {
                            self.last_lookup = Some((canonical, index));
                        }
                    }
                    index
                }
                None => SAMSequenceRecord::UNAVAILABLE_SEQUENCE_INDEX,
            },
        };
        let advance = self.current != reference || self.current == -1;
        if self.current == -1 {
            self.pending.skip_initial(reference.max(0) as usize);
            self.current = reference;
        } else if advance && reference != self.current.wrapping_add(1) {
            return Err(invalid(format!("Sequence {} added out of order currentReferenceIndex: {}, referenceIndex:{reference}",name.unwrap_or("null"),self.current)));
        }
        let next = self
            .pending
            .checked_feature(reference, feature, file_position)?;
        self.finalizeFeature(file_position)?;
        self.pending.previous = Some(next);
        if advance {
            self.advanceToReference(reference)?;
        }
        Ok(())
    }

    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<TabixIndex> {
        self.finalizeFeature(final_file_position)?;
        let names = self
            .dictionary
            .getSequences()
            .iter()
            .map(|record| {
                record
                    .getSequenceName()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid("Unnamed sequence in dictionary"))
            })
            .collect::<io::Result<Vec<_>>>()?;
        self.pending.finish(self.format, names)
    }
}
