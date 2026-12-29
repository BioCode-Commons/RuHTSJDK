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
        BinningIndexBuilder, BinningIndexContent, Chunk, FeatureToBeIndexed, SAMException,
        SAMSequenceDictionary,
    },
    tribble::{index::IndexCreator, Feature},
};
use std::{borrow::Cow, collections::HashSet, fmt, io};

pub(crate) fn invalid(message: impl Into<String>) -> io::Error {
    unchecked("java.lang.IllegalArgumentException", message)
}
/// No IOException. A writer passes these on as they are.
pub(super) fn unchecked(class: &'static str, message: impl Into<String>) -> io::Error {
    let exception = SAMException::withClassName(class, message);
    io::Error::new(io::ErrorKind::InvalidInput, exception)
}

#[derive(Debug)]
struct TabixFeature {
    reference: i32,
    start: i32,
    end: i32,
    file_start: i64,
    file_end: i64,
}
impl TabixFeature {
    fn located(&self, locate: &dyn Fn(i64) -> i64) -> Self {
        let mut feature = Self { ..*self };
        feature.relocate(locate);
        feature
    }
    /// Replace the marks by file pointers. An end that is not set is -1, which stays.
    fn relocate(&mut self, locate: &dyn Fn(i64) -> i64) {
        self.file_start = locate(self.file_start);
        self.file_end = locate(self.file_end);
    }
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
    previous: Option<TabixFeature>,
}

impl PendingFeatures {
    pub(super) fn skip_initial(&mut self, n: usize) {
        self.contents.resize_with(n, || None);
    }
    pub(super) fn add(
        &mut self,
        reference: i32,
        feature: &dyn Feature,
        position: i64,
        locate: &dyn Fn(i64) -> i64,
    ) -> io::Result<()> {
        let next = TabixFeature {
            reference,
            start: feature.getStart(),
            end: feature.getEnd(),
            file_start: position,
            file_end: -1,
        };
        if let Some(previous) = &self.previous {
            if previous.compare(&next) > 0 {
                let (previous, next) = (previous.located(locate), next.located(locate));
                return Err(invalid(format!(
                    "Features added out of order: previous ({previous}) > next ({next})"
                )));
            }
        }
        self.finalize_feature(position, locate)?;
        self.previous = Some(next);
        Ok(())
    }
    // Equivalence: EQH-INDEX-MARKS
    pub(super) fn relocate(&mut self, locate: &dyn Fn(i64) -> i64) {
        for content in self.contents.iter_mut().flatten() {
            content.relocate(locate);
        }
        if let Some(builder) = &mut self.builder {
            builder.relocate(locate);
        }
        if let Some(previous) = &mut self.previous {
            previous.relocate(locate);
        }
    }
    fn finalize_feature(&mut self, end: i64, locate: &dyn Fn(i64) -> i64) -> io::Result<()> {
        if let Some(previous) = &mut self.previous {
            previous.file_end = end;
            if previous.file_start >= end {
                return Err(invalid(format!(
                    "Feature start position {} >= feature end position {}",
                    locate(previous.file_start),
                    locate(end)
                )));
            }
            if end == -1 {
                let class = "java.lang.IllegalStateException";
                return Err(unchecked(class, "End position is not set"));
            }
            self.builder
                .as_mut()
                .ok_or_else(|| invalid("Missing reference index builder"))?
                .processFeature(previous)
                .map_err(|e| unchecked("java.lang.ArrayIndexOutOfBoundsException", e))?;
        }
        Ok(())
    }
    fn complete_reference(&mut self) {
        if let Some(builder) = &mut self.builder {
            self.contents.push(builder.generateIndexContent());
        }
    }
    /// If there is no length, the old reference is complete all the same. `finish` then completes
    /// it again and fails, as in HTSJDK: there is no index after a feature that was refused here.
    pub(super) fn advance(
        &mut self,
        reference: i32,
        length: impl FnOnce() -> io::Result<i32>,
    ) -> io::Result<()> {
        self.complete_reference();
        let length = length()?;
        self.builder = Some(BinningIndexBuilder::withSequenceLength(reference, length));
        Ok(())
    }
    pub(super) fn finish(
        &mut self,
        format: TabixFormat,
        names: Vec<String>,
        position: i64,
    ) -> io::Result<TabixIndex> {
        self.finalize_feature(position, &|position| position)?;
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
}
impl IndexCreator for TabixIndexCreator<'_> {
    type Output = TabixIndex;
    fn addFeature(&mut self, feature: &dyn Feature, file_position: i64) -> io::Result<()> {
        self.addFeatureAt(feature, file_position, &|position| position)
    }
    // Equivalence: EQH-INDEX-MARKS
    fn addFeatureAt(
        &mut self,
        feature: &dyn Feature,
        mark: i64,
        locate: &dyn Fn(i64) -> i64,
    ) -> io::Result<()> {
        let name = feature
            .getContig()
            .ok_or_else(|| invalid("Feature has no contig"))?;
        let advance = self.names.last().is_none_or(|current| current != name);
        if advance && self.seen.contains(name) {
            return Err(invalid(format!(
                "Sequence {} added out sequence of order",
                feature.description()
            )));
        }
        let reference = self.names.len() as i32 - i32::from(!advance);
        self.pending.add(reference, feature, mark, locate)?;
        if advance {
            let length = || {
                Ok(if let Some(dict) = self.dictionary.as_deref() {
                    dict.getSequence(name).ok_or_else(||unchecked("java.lang.NullPointerException", "Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because the return value of \"htsjdk.samtools.SAMSequenceDictionary.getSequence(String)\" is null"))?.getSequenceLength()
                } else {
                    0
                })
            };
            self.pending.advance(reference, length)?;
            self.names.push(name.to_owned());
            self.seen.insert(name.to_owned());
        }
        Ok(())
    }
    fn relocate(&mut self, locate: &dyn Fn(i64) -> i64) {
        self.pending.relocate(locate);
    }
    fn finalizeIndex(&mut self, final_file_position: i64) -> io::Result<TabixIndex> {
        self.pending
            .finish(self.format, self.names.clone(), final_file_position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::{samtools::SAMSequenceRecord, tribble::SimpleFeature};

    #[test]
    fn no_index_after_a_sequence_that_the_dictionary_lacks() {
        let mut dictionary = SAMSequenceDictionary::new();
        for name in ["a", "b"] {
            let record = SAMSequenceRecord::new(name, 1000).unwrap();
            dictionary.addSequence(record).unwrap();
        }
        let run = |names: &[&str]| {
            let format = TabixFormat::VCF;
            let mut creator = TabixIndexCreator::withDictionary(&dictionary, format);
            let mut failed = 0;
            for (i, &name) in names.iter().enumerate() {
                let feature = SimpleFeature::new(name, 5, 6);
                let position = 100 * i as i64;
                failed += i32::from(creator.addFeature(&feature, position).is_err());
            }
            let index = creator.finalizeIndex(1000);
            (failed, index.map(|_| ()).map_err(|e| e.to_string()))
        };
        assert_eq!(run(&["a", "b"]), (0, Ok(())));
        let message = "sequenceNames.size() != indices.length".to_owned();
        assert_eq!(run(&["a", "b", "x"]), (1, Err(message)));
        assert!(matches!(run(&["x"]), (1, Err(_))));
    }
}
