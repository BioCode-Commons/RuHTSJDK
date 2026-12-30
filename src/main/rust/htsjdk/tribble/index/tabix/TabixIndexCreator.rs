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

//! Build a Tabix index in contig encounter order. The start offset of the
//! next feature supplies the exclusive end of the preceding feature.
#![allow(non_snake_case)]

use super::{TabixFormat, TabixIndex};
use crate::htsjdk::{
    samtools::{
        BinningIndexBuilder, BinningIndexContent, Chunk, FeatureToBeIndexed, SAMSequenceDictionary,
    },
    tribble::{index::IndexCreator, Feature},
};
use std::{borrow::Cow, collections::HashSet, fmt, io};

pub(super) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

#[derive(Debug)]
pub(super) struct TabixFeature {
    reference: i32,
    start: i32,
    end: i32,
    file_start: i64,
    file_end: i64,
}
impl TabixFeature {
    fn compare(&self, other: &Self) -> i32 {
        if self.reference == other.reference {
            self.start.wrapping_sub(other.start)
        } else {
            self.reference.wrapping_sub(other.reference)
        }
    }
}
impl FeatureToBeIndexed for TabixFeature {
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
    fn getIndexingBin(&self) -> Option<i32> {
        None
    }
    fn getChunk(&self) -> Chunk {
        Chunk::new(self.file_start, self.file_end)
    }
}
impl fmt::Display for TabixFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f,"TabixFeature{{referenceIndex={}, start={}, end={}, featureStartFilePosition={}, featureEndFilePosition={}}}",self.reference,self.start,self.end,self.file_start,self.file_end)
    }
}

/// Both upstream creators defer the last feature of a reference. Preserve
/// that ordering so an offset at a contig change closes the old reference.
#[derive(Default, Debug)]
pub(super) struct PendingFeatures {
    contents: Vec<Option<BinningIndexContent>>,
    builder: Option<BinningIndexBuilder>,
    pub(super) previous: Option<TabixFeature>,
}

impl PendingFeatures {
    pub(super) fn skip_initial(&mut self, n: usize) {
        self.contents.resize_with(n, || None);
    }
    pub(super) fn checked_feature(
        &self,
        reference: i32,
        feature: &dyn Feature,
        position: i64,
    ) -> io::Result<TabixFeature> {
        let next = TabixFeature {
            reference,
            start: feature.getStart(),
            end: feature.getEnd(),
            file_start: position,
            file_end: -1,
        };
        if let Some(previous) = &self.previous {
            if previous.compare(&next) > 0 {
                return Err(invalid(format!(
                    "Features added out of order: previous ({previous}) > next ({next})"
                )));
            }
        }
        Ok(next)
    }
    pub(super) fn finalize_feature(&mut self, end: i64) -> io::Result<()> {
        if let Some(previous) = &mut self.previous {
            previous.file_end = end;
            if previous.file_start >= end {
                return Err(invalid(format!(
                    "Feature start position {} >= feature end position {end}",
                    previous.file_start
                )));
            }
            if end == -1 {
                return Err(invalid("End position is not set"));
            }
            self.builder
                .as_mut()
                .ok_or_else(|| invalid(r#"Cannot invoke "htsjdk.samtools.BinningIndexBuilder.processFeature(htsjdk.samtools.BinningIndexBuilder$FeatureToBeIndexed)" because "this.indexBuilder" is null"#))?
                .processFeature(previous)
                .map_err(invalid)?;
        }
        Ok(())
    }
    pub(super) fn complete_reference(&mut self) {
        if let Some(builder) = &mut self.builder {
            self.contents.push(builder.generateIndexContent());
        }
    }
    pub(super) fn begin_reference(&mut self, reference: i32, length: i32) {
        self.builder = Some(BinningIndexBuilder::withSequenceLength(reference, length));
    }
    pub(super) fn finish(
        &mut self,
        format: TabixFormat,
        names: Vec<String>,
    ) -> io::Result<TabixIndex> {
        self.complete_reference();
        let mut indices = self.contents.clone();
        if indices.len() < names.len() {
            indices.resize_with(names.len(), || None);
        }
        TabixIndex::new(format, names, indices)
    }
}

pub struct TabixIndexCreator<'a> {
    format: TabixFormat,
    dictionary: Option<Cow<'a, SAMSequenceDictionary>>,
    names: Vec<String>,
    seen: HashSet<String>,
    pending: PendingFeatures,
}
impl<'a> TabixIndexCreator<'a> {
    pub fn new(format: TabixFormat) -> Self {
        Self::withDictionary(None, format)
    }

    /// Owned equivalent for writers that outlive the builder or move to a
    /// worker thread. The borrowed constructor remains allocation-free.
    pub fn withOwnedDictionary(
        dictionary: Option<SAMSequenceDictionary>,
        format: TabixFormat,
    ) -> Self {
        Self {
            dictionary: dictionary.map(Cow::Owned),
            ..Self::new(format)
        }
    }

    /// The dictionary supplies lengths only. References absent from the
    /// feature stream are omitted even if the dictionary includes them.
    pub fn withDictionary(
        dictionary: impl Into<Option<&'a SAMSequenceDictionary>>,
        format: TabixFormat,
    ) -> Self {
        Self {
            format,
            dictionary: dictionary.into().map(Cow::Borrowed),
            names: Vec::new(),
            seen: HashSet::new(),
            pending: PendingFeatures::default(),
        }
    }

    fn advanceToReference(&mut self, name: &str) -> io::Result<()> {
        // Java appends the previous index before consulting the dictionary.
        // A failed lookup leaves that entry in place if the caller retries.
        self.pending.complete_reference();
        let length = if let Some(dict) = self.dictionary.as_deref() {
            dict.getSequence(name).ok_or_else(||invalid("Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because the return value of \"htsjdk.samtools.SAMSequenceDictionary.getSequence(String)\" is null"))?.getSequenceLength()
        } else {
            0
        };
        self.pending
            .begin_reference(self.names.len() as i32, length);
        self.names.push(name.to_owned());
        self.seen.insert(name.to_owned());
        Ok(())
    }
}
impl IndexCreator for TabixIndexCreator<'_> {
    type Output = TabixIndex;
    fn addFeature(&mut self, feature: &dyn Feature, file_position: i64) -> io::Result<()> {
        let name = feature
            .getContig()
            .ok_or_else(|| invalid("Feature has no contig"))?;
        let advance = self.names.last().is_none_or(|current| current != name);
        if advance && self.seen.contains(name) {
            return Err(invalid(format!(
                "Sequence {name} added out sequence of order"
            )));
        }
        let reference = self.names.len() as i32 - i32::from(!advance);
        let next = self
            .pending
            .checked_feature(reference, feature, file_position)?;
        self.pending.finalize_feature(file_position)?;
        self.pending.previous = Some(next);
        if advance {
            self.advanceToReference(name)?;
        }
        Ok(())
    }
    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<TabixIndex> {
        self.pending.finalize_feature(final_file_position)?;
        self.pending.finish(self.format, self.names.clone())
    }
}
