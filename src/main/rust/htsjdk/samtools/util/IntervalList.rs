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

//! Ordered collections of one-based closed intervals, SAM-style text I/O,
//! and set operations over sequences in dictionary order.
//!
//! Each list owns its header. Methods that combine borrowed lists do not
//! mutate a source header through a shared Java reference. Mutating methods
//! such as sort and addOther update the receiver's header directly.
#![allow(non_snake_case)]

use super::{
    super::{
        SAMException, SAMFileHeader, SAMSequenceDictionary, SAMSequenceRecord, SAMTextHeaderCodec,
        SortOrder,
    },
    BufferedLineReader, FileExtensions, Interval, IntervalCoordinateComparator, IntervalListWriter,
    Locatable, OverlapDetector,
};
use crate::htsjdk::samtools::query_interval::sort_intervals;
use crate::htsjdk::tribble::IntervalList::IntervalListCodec;
use std::{
    collections::{HashMap, HashSet},
    io::{self, Read},
    iter::Peekable,
    path::Path,
};

#[derive(Debug, PartialEq, Eq)]
pub struct IntervalList {
    header: SAMFileHeader,
    intervals: Vec<Interval>,
}

impl IntervalList {
    pub const INTERVAL_LIST_FILE_EXTENSION: &'static str = FileExtensions::INTERVAL_LIST;

    pub fn new(header: SAMFileHeader) -> Self {
        Self {
            header,
            intervals: Vec::new(),
        }
    }

    pub fn withDictionary(dictionary: SAMSequenceDictionary) -> Self {
        Self::new(SAMFileHeader::withSequenceDictionary(dictionary))
    }

    pub fn getHeader(&self) -> &SAMFileHeader {
        &self.header
    }

    pub fn getHeaderMut(&mut self) -> &mut SAMFileHeader {
        &mut self.header
    }

    pub fn iterator(&self) -> std::slice::Iter<'_, Interval> {
        self.intervals.iter()
    }

    pub fn add(&mut self, interval: Interval) -> Result<(), String> {
        if self.header.getSequence(interval.getContig()).is_none() {
            return Err(format!(
                "Cannot add interval {interval}, contig not in header"
            ));
        }
        self.intervals.push(interval);
        Ok(())
    }

    /// Validate in insertion order. A failure leaves the accepted prefix in place.
    pub fn addall(&mut self, intervals: impl IntoIterator<Item = Interval>) -> Result<(), String> {
        for interval in intervals {
            self.add(interval)?;
        }
        Ok(())
    }

    /// Java may refuse a list with a negative position, because differences can overflow.
    pub fn sort(&mut self) -> Result<(), String> {
        let cmp = IntervalCoordinateComparator::fromHeader(&self.header);
        let suspect = |i: &Interval| i.getStart().min(i.getEnd()) < 0;
        sort_intervals(&mut self.intervals, suspect, |a, b| cmp.compare(a, b))?;
        self.header.setSortOrder(SortOrder::coordinate);
        Ok(())
    }

    pub fn padded(&self, padding: i32) -> Result<Self, String> {
        self.paddedSides(padding, padding)
    }

    pub fn paddedSides(&self, before: i32, after: i32) -> Result<Self, String> {
        if before < 0 || after < 0 {
            return Err("Padding values must be >= 0.".to_owned());
        }
        let mut result = self.empty_copy()?;
        result.intervals.reserve_exact(self.intervals.len());
        for interval in self {
            let record = result
                .header
                .getSequence(interval.getContig())
                .ok_or_else(|| format!("Cannot add interval {interval}, contig not in header"))?;
            let start = interval.getStart().wrapping_sub(before).max(1);
            let end = interval
                .getEnd()
                .wrapping_add(after)
                .min(record.getSequenceLength());
            // Clamp and validate first, even with zero padding. An unchanged
            // interval can share its immutable contig and name with the input.
            let padded = if start == interval.getStart() && end == interval.getEnd() {
                interval.clone()
            } else {
                Interval::withStrandAndName(
                    interval.getContig(),
                    start,
                    end,
                    interval.isNegativeStrand(),
                    interval.getName(),
                )
            };
            // The lookup above checked the same contig against this header.
            result.intervals.push(padded);
        }
        Ok(result)
    }

    pub fn sorted(&self) -> Result<Self, String> {
        let mut result = Self::copyOf(self)?;
        result.sort()?;
        Ok(result)
    }

    pub fn uniqued(&self) -> Result<Self, String> {
        self.uniquedWithNames(true)
    }

    pub fn uniquedWithNames(&self, concatenate_names: bool) -> Result<Self, String> {
        // Unlike the static getUniqueIntervals overload, always sort here.
        // Keep the original header's declared order in the final result.
        let intervals =
            self.sorted()?
                .getUniqueIntervalsWithOptions(true, concatenate_names, false)?;
        let mut result = self.empty_copy()?;
        result.intervals = intervals;
        Ok(result)
    }

    pub fn unique(&mut self) -> Result<(), String> {
        self.uniqueWithNames(true)
    }

    pub fn uniqueWithNames(&mut self, concatenate_names: bool) -> Result<(), String> {
        self.sort()?;
        self.intervals = self.getUniqueIntervalsWithNames(concatenate_names)?;
        Ok(())
    }

    pub fn getIntervals(&self) -> &[Interval] {
        &self.intervals
    }

    /// The legacy instance methods sort the receiver if necessary.
    pub fn getUniqueIntervals(&mut self) -> Result<Vec<Interval>, String> {
        self.getUniqueIntervalsWithNames(true)
    }

    pub fn getUniqueIntervalsWithNames(
        &mut self,
        concatenate_names: bool,
    ) -> Result<Vec<Interval>, String> {
        if self.header.getSortOrder() != SortOrder::coordinate {
            self.sort()?;
        }
        self.getUniqueIntervalsWithOptions(true, concatenate_names, false)
    }

    /// The static overloads default combine_abutting to true and
    /// enforce_same_strands to false. A coordinate-sorted header is trusted.
    pub fn getUniqueIntervalsWithOptions(
        &self,
        combine_abutting: bool,
        concatenate_names: bool,
        enforce_same_strands: bool,
    ) -> Result<Vec<Interval>, String> {
        let sorted;
        let source = if self.header.getSortOrder() == SortOrder::coordinate {
            self
        } else {
            sorted = self.sorted()?;
            &sorted
        };
        IntervalMergerIterator::new(
            source.iterator().cloned(),
            combine_abutting,
            enforce_same_strands,
            concatenate_names,
        )
        .collect()
    }

    pub fn breakIntervalsAtBandMultiples(
        intervals: &[Interval],
        band_multiple: i32,
    ) -> Result<Vec<Interval>, String> {
        let mut result = Vec::new();
        for i in intervals {
            if i.getEnd() < i.getStart() {
                result.push(i.clone());
                continue;
            }
            if band_multiple == 0 {
                return Err("/ by zero".to_owned());
            }
            let first = i.getStart().wrapping_div(band_multiple);
            let last = i.getEnd().wrapping_div(band_multiple);
            if first == last {
                result.push(i.clone());
                continue;
            }
            let mut start = i.getStart();
            for index in first..=last {
                let next = index.wrapping_add(1).wrapping_mul(band_multiple);
                let end = next.wrapping_sub(1).min(i.getEnd());
                let ordinal = index.wrapping_sub(first).wrapping_add(1);
                let name = format!("{}.{ordinal}", i.getName().unwrap_or("null"));
                result.push(Interval::withStrandAndName(
                    i.getContig(),
                    start,
                    end,
                    i.isNegativeStrand(),
                    Some(&name),
                ));
                start = next;
            }
        }
        Ok(result)
    }

    fn merge(intervals: &[Interval], concatenate_names: bool) -> Interval {
        // Called only for a nonempty merger group.
        let first = &intervals[0];
        if intervals.len() == 1 {
            return first.clone();
        }
        let mut start = first.getStart();
        let mut end = first.getEnd();
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        for interval in intervals {
            start = start.min(interval.getStart());
            end = end.max(interval.getEnd());
            if let Some(name) = interval.getName() {
                if seen.insert(name) {
                    names.push(name);
                }
            }
        }
        let joined;
        let name = if concatenate_names && !names.is_empty() {
            joined = names.join("|");
            Some(joined.as_str())
        } else {
            names.first().copied()
        };
        Interval::withStrandAndName(
            first.getContig(),
            start,
            end,
            first.isNegativeStrand(),
            name,
        )
    }

    pub fn getBaseCount(&self) -> i64 {
        Interval::countBases(&self.intervals)
    }

    pub fn getUniqueBaseCount(&self) -> Result<i64, String> {
        Ok(self.uniqued()?.getBaseCount())
    }

    pub fn size(&self) -> i32 {
        self.intervals.len() as i32
    }

    pub(super) fn empty_copy(&self) -> Result<Self, String> {
        Ok(Self::new(
            self.header.tryClone().map_err(|e| e.to_string())?,
        ))
    }

    pub fn copyOf(list: &Self) -> Result<Self, String> {
        let mut copy = list.empty_copy()?;
        copy.intervals.clone_from(&list.intervals);
        Ok(copy)
    }

    pub fn fromFile(file: impl AsRef<Path>) -> io::Result<Self> {
        Self::fromPath(file)
    }

    pub fn fromPath(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let input = super::IOUtil::openFileForBufferedReading(path).map_err(|e| {
            io::Error::new(
                e.getCause().map_or(io::ErrorKind::Other, io::Error::kind),
                e,
            )
        })?;
        Self::fromReader(input)
    }

    pub fn fromName(header: SAMFileHeader, sequence_name: &str) -> Result<Self, String> {
        let mut result = Self::new(header);
        let end = result.header.getSequence(sequence_name).ok_or(
            "Cannot invoke \"htsjdk.samtools.SAMSequenceRecord.getSequenceLength()\" because the return value of \"htsjdk.samtools.SAMFileHeader.getSequence(String)\" is null")?.getSequenceLength();
        result.add(Interval::new(sequence_name, 1, end))?;
        Ok(result)
    }

    pub fn fromFiles<P: AsRef<Path>>(files: impl IntoIterator<Item = P>) -> io::Result<Self> {
        let lists = files
            .into_iter()
            .map(Self::fromFile)
            .collect::<io::Result<Vec<_>>>()?;
        Self::concatenateAll(lists.iter()).map_err(io::Error::other)
    }

    /// Consume SAM header lines first, preserving the first body line.
    /// A header-only file is valid. An empty file is not an interval list.
    pub fn fromReader(input: impl Read) -> io::Result<Self> {
        let mut reader = BufferedLineReader::ofJava(input);
        let mut read = || {
            reader.readLine().map_err(|e| {
                io::Error::new(
                    e.kind(),
                    SAMException::withMessageAndCause("Error parsing interval list.", e),
                )
            })
        };
        let mut text = String::with_capacity(4096);
        let mut line = read()?;
        while let Some(header_line) = line.as_deref().filter(|s| s.starts_with('@')) {
            text.push_str(header_line);
            text.push('\n');
            line = read()?;
        }
        if text.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                super::IOUtilError::new(
                    "java.lang.IllegalStateException",
                    "Interval list file must contain header. ",
                ),
            ));
        }
        let header = SAMTextHeaderCodec::new()
            .decode(
                &mut BufferedLineReader::fromString(&text),
                Some("BufferedReader"),
            )
            .map_err(io::Error::other)?;
        let mut result = Self::new(header);
        if line.is_some() {
            let codec =
                IntervalListCodec::withDictionary(result.header.getSequenceDictionary().clone());
            while let Some(record) = line {
                if let Some(interval) = IntervalListCodec::decode(&codec, &record)? {
                    result.intervals.push(interval);
                }
                line = read()?;
            }
        }
        Ok(result)
    }

    pub fn write(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.write_file(path.as_ref(), false)
    }

    /// Like write, opting into parallel gzip compression for large regular files.
    pub fn writeBulk(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.write_file(path.as_ref(), true)
    }

    fn write_file(&self, path: &Path, bulk: bool) -> io::Result<()> {
        let mut writer = IntervalListWriter::open(path, Some(&self.header), bulk)?;
        let failure = |e: io::Error| {
            let path = super::IOUtil::absolutePath(path).unwrap_or_else(|_| path.to_owned());
            let message = format!(
                "Error writing out interval list to file: {}",
                path.display()
            );
            io::Error::new(e.kind(), SAMException::withMessageAndCause(message, e))
        };
        for interval in self {
            writer.write(interval).map_err(failure)?;
        }
        writer.close().map_err(failure)
    }

    /// Match SequenceUtil.assertSequenceDictionariesEqual, including aliases
    /// and the order of optional attributes in diagnostics.
    fn compatible(&self, other: &Self) -> Result<(), String> {
        let left = self.header.getSequenceDictionary().getSequences();
        let right = other.header.getSequenceDictionary().getSequences();
        if left.len() != right.len() {
            return Err(format!(
                "Sequence dictionaries are not the same size ({}, {})",
                left.len(),
                right.len()
            ));
        }
        fn display(record: &SAMSequenceRecord) -> String {
            let mut text = format!(
                "{}/{}/{}",
                record.getSequenceIndex(),
                record.getSequenceLength(),
                record.getSequenceName().unwrap_or("null")
            );
            for (k, v) in record.getAttributes() {
                text.push('/');
                text.push_str(k);
                text.push('=');
                text.push_str(v);
            }
            text
        }
        for (i, (a, b)) in left.iter().zip(right).enumerate() {
            if !a.isSameSequence(Some(b))? {
                return Err(format!(
                    "Sequences at index {i} don't match: {} {}",
                    display(a),
                    display(b)
                ));
            }
        }
        Ok(())
    }

    pub fn intersection(&self, other: &Self) -> Result<Self, String> {
        self.compatible(other)?;
        let mut result = self.empty_copy()?;
        let detector = OverlapDetector::create(&self.intervals)?;
        for right in other {
            for left in detector.getOverlaps(right) {
                result.add(right.intersect(&left)?)?;
            }
        }
        result.uniqued()
    }

    pub fn intersectionAll<'a>(
        lists: impl IntoIterator<Item = &'a Self>,
    ) -> Result<Option<Self>, String> {
        let mut iter = lists.into_iter();
        let Some(first) = iter.next() else {
            return Ok(None);
        };
        let Some(second) = iter.next() else {
            return Self::copyOf(first).map(Some);
        };
        let mut result = first.intersection(second)?;
        for list in iter {
            result = result.intersection(list)?;
        }
        Ok(Some(result))
    }

    pub fn concatenate(&self, other: &Self) -> Result<Self, String> {
        let mut result = self.empty_copy()?;
        result.addOther(self)?.addOther(other)?;
        Ok(result)
    }

    pub fn addOther(&mut self, other: &Self) -> Result<&mut Self, String> {
        self.compatible(other)?;
        self.header.setSortOrder(SortOrder::unsorted);
        self.addall(other.iterator().cloned())?;
        Ok(self)
    }

    pub fn concatenateAll<'a>(lists: impl IntoIterator<Item = &'a Self>) -> Result<Self, String> {
        let mut iter = lists.into_iter();
        let first = iter
            .next()
            .ok_or("Cannot combine empty collection of IntervalLists")?;
        let mut result = first.empty_copy()?;
        // HTSJDK takes the very header of the first list, so its sequences are
        // equal to themselves even if an M5 is no number.
        result.header.setSortOrder(SortOrder::unsorted);
        result.addall(first.iterator().cloned())?;
        for list in iter {
            result.addOther(list)?;
        }
        Ok(result)
    }

    pub fn union(&self, other: &Self) -> Result<Self, String> {
        Self::unionAll([self, other])
    }

    pub fn unionAll<'a>(lists: impl IntoIterator<Item = &'a Self>) -> Result<Self, String> {
        Self::concatenateAll(lists)?.uniqued()
    }

    pub fn invert(&self) -> Result<Self, String> {
        let mut inverse = self.empty_copy()?;
        let mut groups: HashMap<i32, Vec<Interval>> = HashMap::new();
        for i in self.uniqued()? {
            let index = self.header.getSequenceIndex(i.getContig());
            if index == SAMSequenceRecord::UNAVAILABLE_SEQUENCE_INDEX {
                return Err(format!("Cannot add interval {i}, contig not in header"));
            }
            groups.entry(index).or_default().push(i);
        }

        let mut ordinal = 0i32;
        for sequence in self.header.getSequenceDictionary().getSequences() {
            let mut gap = |start, end| {
                ordinal = ordinal.wrapping_add(1);
                let name = format!("interval-{ordinal}");
                inverse.add(Interval::withStrandAndName(
                    sequence.getSequenceName(),
                    start,
                    end,
                    false,
                    Some(&name),
                ))
            };
            let mut covered = 0i32;
            if let Some(group) = groups.get(&sequence.getSequenceIndex()) {
                for interval in group {
                    if interval.getStart() > covered.wrapping_add(1) {
                        gap(covered.wrapping_add(1), interval.getStart().wrapping_sub(1))?;
                    }
                    covered = interval.getEnd();
                }
            }
            if sequence.getSequenceLength() > covered {
                gap(covered.wrapping_add(1), sequence.getSequenceLength())?;
            }
        }
        Ok(inverse)
    }

    pub fn subtract(&self, rhs: &Self) -> Result<Self, String> {
        self.intersection(&rhs.invert()?)
    }

    pub fn subtractAll<'a>(
        lhs: impl IntoIterator<Item = &'a Self>,
        rhs: impl IntoIterator<Item = &'a Self>,
    ) -> Result<Self, String> {
        Self::unionAll(lhs)?.subtract(&Self::unionAll(rhs)?)
    }

    pub fn difference(&self, other: &Self) -> Result<Self, String> {
        self.subtract(other)?.union(&other.subtract(self)?)
    }

    pub fn differenceAll<'a>(
        lhs: impl IntoIterator<Item = &'a Self>,
        rhs: impl IntoIterator<Item = &'a Self>,
    ) -> Result<Self, String> {
        Self::unionAll(lhs)?.difference(&Self::unionAll(rhs)?)
    }

    /// Keep every matching interval from the left list in input order.
    pub fn overlaps(&self, rhs: &Self) -> Result<Self, String> {
        let mut right = self.empty_copy()?;
        right.addOther(rhs)?;
        let mut detector = OverlapDetector::new(0, 0);
        for interval in right.uniqued()? {
            detector.addLhs(-1, &interval)?;
        }
        let mut result = Self::new(right.header);
        for interval in self {
            if detector.overlapsAny(interval) {
                result.add(interval.clone())?;
            }
        }
        Ok(result)
    }

    pub fn overlapsAll<'a>(
        lhs: impl IntoIterator<Item = &'a Self>,
        rhs: impl IntoIterator<Item = &'a Self>,
    ) -> Result<Self, String> {
        let mut left = lhs.into_iter().peekable();
        if left.peek().is_none() {
            return Err("Cannot call overlaps with the first collection having empty list of IntervalLists.".to_owned());
        }
        Self::concatenateAll(left)?.overlaps(&Self::unionAll(rhs)?)
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> Result<i32, &'static str> {
        let mut hash = 1i32;
        for interval in self {
            hash = hash.wrapping_mul(31).wrapping_add(interval.hashCode()?);
        }
        Ok(self.header.hashCode()?.wrapping_mul(31).wrapping_add(hash))
    }
}

impl IntoIterator for IntervalList {
    type Item = Interval;
    type IntoIter = std::vec::IntoIter<Interval>;
    fn into_iter(self) -> Self::IntoIter {
        self.intervals.into_iter()
    }
}
impl<'a> IntoIterator for &'a IntervalList {
    type Item = &'a Interval;
    type IntoIter = std::slice::Iter<'a, Interval>;
    fn into_iter(self) -> Self::IntoIter {
        self.iterator()
    }
}

/// The nested IntervalList.IntervalMergerIterator. Each group preserves its
/// first strand. With name concatenation off it preserves the first name,
/// even when that name is absent, and uses bounded memory.
pub struct IntervalMergerIterator<I: Iterator<Item = Interval>> {
    input: Peekable<I>,
    combine_abutting: bool,
    enforce_same_strand: bool,
    concatenate_names: bool,
    pending: Vec<Interval>,
    current: Option<Interval>,
}

impl<I: Iterator<Item = Interval>> IntervalMergerIterator<I> {
    pub fn new(
        intervals: I,
        combine_abutting: bool,
        enforce_same_strand: bool,
        concatenate_names: bool,
    ) -> Self {
        Self {
            input: intervals.peekable(),
            combine_abutting,
            enforce_same_strand,
            concatenate_names,
            pending: Vec::new(),
            current: None,
        }
    }

    pub fn hasNext(&mut self) -> bool {
        self.current.is_some() || self.input.peek().is_some()
    }

    /// Java next(), including the exception on exhaustion.
    pub fn nextInterval(&mut self) -> Result<Interval, String> {
        self.next()
            .unwrap_or_else(|| Err("There were no more elements to give!".to_owned()))
    }

    fn begin(&mut self, interval: Interval) {
        self.current = Some(interval);
    }

    fn finish(&mut self) -> Option<Interval> {
        let current = self.current.take()?;
        if self.pending.is_empty() {
            return Some(current);
        }
        let merged = IntervalList::merge(&self.pending, true);
        self.pending.clear();
        Some(merged)
    }
}

impl<I: Iterator<Item = Interval>> Iterator for IntervalMergerIterator<I> {
    type Item = Result<Interval, String>;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(next) = self.input.next() {
            let Some(current) = self.current.as_mut() else {
                self.begin(next);
                continue;
            };
            if current.overlaps(Some(&next))
                || (self.combine_abutting && current.withinDistanceOf(Some(&next), 1))
            {
                if self.enforce_same_strand && current.isNegativeStrand() != next.isNegativeStrand()
                {
                    // The JVM uses MutableFeature's process-specific identity
                    // here. Include the current span in the native diagnostic.
                    return Some(Err(format!(
                        "Strands were not equal for: {}:{}-{} and {next}",
                        current.getContig().unwrap_or("null"),
                        current.getStart(),
                        current.getEnd()
                    )));
                }
                // Keep the original first coordinate and strand for the
                // overlap check. Only a group with two or more intervals
                // and concatenated names needs a copy of the first row.
                let end = next.getEnd();
                if self.concatenate_names {
                    if self.pending.is_empty() {
                        self.pending.push(current.clone());
                    }
                    self.pending.push(next);
                }
                current.extend_end(end);
            } else {
                let previous = self.finish();
                self.begin(next);
                return previous.map(Ok);
            }
        }
        self.finish().map(Ok)
    }
}
