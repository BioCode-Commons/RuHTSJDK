/*
 * The MIT License
 *
 * Copyright (c) 2015 The Broad Institute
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

//! Three levels of duplicate ordering for SAM records.
#![allow(non_snake_case)]

use super::{
    util::{CoordMath, JavaComparable},
    DuplicateScoringStrategy, SAMAttributeError, SAMFileHeader, SAMRecord, SAMRecordComparator,
    SAMRecordError, SAMRecordQueryNameComparator, ScoringStrategy,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

type CompareResult<T> = Result<T, SAMRecordError>;
type Keys = [Option<i32>; 3];

// Equivalence: EQH-DUPLICATE-KEYS
/// The keys of the transient attributes. A record keeps their values in an array.
#[derive(Debug, Clone, Copy)]
enum Attr {
    LibraryId,
    ReadCoordinate,
    MateCoordinate,
}

#[derive(Clone, Debug)]
struct State {
    ids: HashMap<String, i16>,
    next: i16,
}
impl Default for State {
    fn default() -> Self {
        Self {
            ids: HashMap::new(),
            next: 1,
        }
    }
}
impl State {
    fn library_id(&mut self, name: &str) -> i16 {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        self.ids.insert(name.to_owned(), id);
        id
    }
    fn populate<'a>(&mut self, headers: impl IntoIterator<Item = &'a SAMFileHeader>) {
        let mut libraries = vec![SAMRecordDuplicateComparator::UNKNOWN_LIBRARY_STRING];
        for h in headers {
            libraries.extend(
                h.getReadGroups()
                    .iter()
                    .filter_map(|group| group.getLibrary()),
            );
        }
        libraries.sort_unstable_by(|a, b| a.javaCompareTo(b).cmp(&0));
        libraries.dedup();
        for name in libraries {
            self.library_id(name);
        }
    }
    // Equivalence: EQH-DUPLICATE-KEYS
    fn cache(&mut self, record: &SAMRecord) -> CompareResult<Keys> {
        if let Some(keys) = record.duplicate_keys() {
            return Ok(keys);
        }
        if self.ids.is_empty() {
            let header=record.getHeader().ok_or_else(||SAMRecordError::NullPointer(
                "Cannot invoke \"htsjdk.samtools.SAMFileHeader.getReadGroups()\" because \"header\" is null".into()))?;
            self.populate([header]);
        }
        let library = self.library_id(library_name(record)?);
        Self::coordinates(record, library)
    }

    fn coordinates(record: &SAMRecord, library: i16) -> CompareResult<Keys> {
        record.init_duplicate_keys(library, |keys| {
            keys[Attr::ReadCoordinate as usize] = Some(if record.getReadNegativeStrandFlag() {
                record.getUnclippedEnd()?
            } else {
                record.getUnclippedStart()?
            });
            keys[Attr::MateCoordinate as usize] = Some(mate_coordinate(record)?);
            Ok(())
        })
    }
}

fn library_name(record: &SAMRecord) -> CompareResult<&str> {
    Ok(record
        .getReadGroup()?
        .and_then(|group| group.getLibrary())
        .unwrap_or(SAMRecordDuplicateComparator::UNKNOWN_LIBRARY_STRING))
}

fn cached(keys: &Keys, key: Attr) -> CompareResult<i32> {
    keys[key as usize].ok_or_else(|| SAMRecordError::NullPointer(
        "Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"htsjdk.samtools.SAMRecord.getTransientAttribute(Object)\" is null".into()))
}
fn both_mapped(record: &SAMRecord) -> CompareResult<bool> {
    Ok(record.getReadPairedFlag()
        && !record.getReadUnmappedFlag()
        && !record.getMateUnmappedFlag()?)
}
fn has_mapped_end(record: &SAMRecord) -> CompareResult<bool> {
    Ok(!record.getReadUnmappedFlag()
        || (record.getReadPairedFlag() && !record.getMateUnmappedFlag()?))
}
fn has_unmapped_end(record: &SAMRecord) -> CompareResult<bool> {
    Ok(record.getReadUnmappedFlag()
        || (record.getReadPairedFlag() && record.getMateUnmappedFlag()?))
}
fn mate_coordinate(record: &SAMRecord) -> CompareResult<i32> {
    if !both_mapped(record)? {
        return Ok(-1);
    }
    let Some(cigar) = DuplicateScoringStrategy::mateCigar(record)? else {
        return Err(SAMAttributeError::Sam(format!(
            "Mate CIGAR (Tag MC) not found: {}",
            record.getSAMString()?
        ))
        .into());
    };
    let start = record.getMateAlignmentStart();
    let elements = cigar.getCigarElements();
    if record.getMateNegativeStrandFlag()? {
        let end = CoordMath::getEnd(start, cigar.getReferenceLength());
        Ok(elements
            .iter()
            .rev()
            .take_while(|e| e.getOperator().isClipping())
            .fold(end, |pos, e| pos.wrapping_add(e.getLength())))
    } else {
        Ok(elements
            .iter()
            .take_while(|e| e.getOperator().isClipping())
            .fold(start, |pos, e| pos.wrapping_sub(e.getLength())))
    }
}

// The numeric values matter. Java returns differences, not just their signs.
fn orientation(record: &SAMRecord) -> CompareResult<i32> {
    let first = if record.getReadNegativeStrandFlag() {
        3
    } else {
        0
    };
    let second = if both_mapped(record)? {
        i32::from(record.getMateNegativeStrandFlag()?)
    } else {
        2
    };
    Ok(first + second)
}
fn compare_orientation(a: i32, b: i32, collapse: bool) -> i32 {
    // FF, FR, F have codes 0..=2. RF, RR, R have codes 3..=5.
    if collapse && (matches!(a, 2 | 5) || matches!(b, 2 | 5)) && a / 3 == b / 3 {
        0
    } else {
        a - b
    }
}

/// The comparator assigns library identifiers in Java string order when
/// initialized with headers. Additional libraries receive ids on first use.
/// Coordinate and library caches belong to the records, not the comparator.
#[derive(Debug)]
pub struct SAMRecordDuplicateComparator {
    header_ids: State,
    // Only allocated for a comparator without headers or an extra library.
    state: Mutex<Option<State>>,
    /// The position in `ScoringStrategy::values()`.
    strategy: AtomicUsize,
}
impl Default for SAMRecordDuplicateComparator {
    fn default() -> Self {
        Self::with(State::default())
    }
}
impl SAMRecordDuplicateComparator {
    pub const UNKNOWN_LIBRARY_STRING: &'static str = "Unknown Library";
    pub fn new() -> Self {
        Self::default()
    }
    fn with(state: State) -> Self {
        let strategy = ScoringStrategy::TOTAL_MAPPED_REFERENCE_LENGTH;
        Self {
            header_ids: state,
            state: Mutex::new(None),
            strategy: AtomicUsize::new(strategy as usize),
        }
    }
    pub fn withHeader(header: &SAMFileHeader) -> Self {
        Self::withHeaders([header])
    }
    pub fn withHeaders<'a>(headers: impl IntoIterator<Item = &'a SAMFileHeader>) -> Self {
        let mut state = State::default();
        state.populate(headers);
        Self::with(state)
    }
    pub fn setScoringStrategy(&self, strategy: ScoringStrategy) {
        self.strategy.store(strategy as usize, Ordering::Relaxed);
    }
    // Equivalence: EQH-DUPLICATE-KEYS
    /// Reading a header-assigned ID cannot change any subsequent ID.
    /// Retain the serial path for a first CIGAR validation, a comparator
    /// without headers or a library outside those headers.
    fn keys_for(&self, record: &SAMRecord) -> CompareResult<Keys> {
        if let Some(keys) = record.duplicate_keys() {
            return Ok(keys);
        }
        if !self.header_ids.ids.is_empty() && record.has_decoded_cigar() {
            if let Some(&id) = self.header_ids.ids.get(library_name(record)?) {
                return State::coordinates(record, id);
            }
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .get_or_insert_with(|| self.header_ids.clone())
            .cache(record)
    }

    fn keys(&self, a: &SAMRecord, b: &SAMRecord) -> CompareResult<[Keys; 2]> {
        Ok([self.keys_for(a)?, self.keys_for(b)?])
    }
    fn compare_keys(
        &self,
        a: &SAMRecord,
        b: &SAMRecord,
        [keys_a, keys_b]: [Keys; 2],
        collapse: bool,
        consider_pairing: bool,
    ) -> CompareResult<i32> {
        if a.getHeader().is_none() || b.getHeader().is_none() {
            return Err(SAMRecordError::IllegalArgument(
                "Records must have non-null SAMFileHeaders to be compared".into(),
            ));
        }
        let difference = |key: Attr| -> CompareResult<i32> {
            Ok(cached(&keys_a, key)?.wrapping_sub(cached(&keys_b, key)?))
        };
        let mut cmp = difference(Attr::LibraryId)?;
        if cmp == 0 {
            cmp = match (a.getReferenceIndex()?, b.getReferenceIndex()?) {
                (-1, -1) => 0,
                (-1, _) => 1,
                (_, -1) => -1,
                (left, right) => left.wrapping_sub(right),
            };
        }
        if cmp == 0 {
            cmp = difference(Attr::ReadCoordinate)?;
        }
        if cmp == 0 {
            cmp = compare_orientation(orientation(a)?, orientation(b)?, collapse);
        }
        if both_mapped(a)? && both_mapped(b)? {
            if cmp == 0 {
                cmp = a
                    .getMateReferenceIndex()?
                    .wrapping_sub(b.getMateReferenceIndex()?);
            }
            if cmp == 0 {
                cmp = difference(Attr::MateCoordinate)?;
            }
        }
        if cmp == 0 {
            cmp = has_mapped_end(b)?.cmp(&has_mapped_end(a)?) as i32;
        }
        if cmp == 0 && consider_pairing {
            cmp = if a.getReadPairedFlag() == b.getReadPairedFlag() {
                has_unmapped_end(a)?.cmp(&has_unmapped_end(b)?) as i32
            } else if a.getReadPairedFlag() {
                -1
            } else {
                1
            };
        }
        Ok(cmp)
    }
    /// Compare for set membership, collapsing fragment and paired orientations
    /// that share the same read strand.
    pub fn duplicateSetCompare(&self, a: &SAMRecord, b: &SAMRecord) -> CompareResult<i32> {
        let keys = self.keys(a, b)?;
        self.compare_keys(a, b, keys, true, false)
    }
}

impl SAMRecordComparator for SAMRecordDuplicateComparator {
    fn fileOrderCompare(&self, a: &SAMRecord, b: &SAMRecord) -> CompareResult<i32> {
        let keys = self.keys(a, b)?;
        self.compare_keys(a, b, keys, false, true)
    }
    fn compare(&self, a: &SAMRecord, b: &SAMRecord) -> CompareResult<i32> {
        let keys = self.keys(a, b)?;
        let mut cmp = self.compare_keys(a, b, keys, false, true)?;
        if cmp == 0 {
            let strategy = ScoringStrategy::values()[self.strategy.load(Ordering::Relaxed)];
            cmp = DuplicateScoringStrategy::compareWithMate(a, b, strategy, true)?;
        }
        if cmp == 0 {
            if a.tryGetReadName()?.is_none() {
                return Err(SAMRecordError::NullPointer("Cannot invoke \"String.compareTo(String)\" because the return value of \"htsjdk.samtools.SAMRecord.getReadName()\" is null".into()));
            }
            cmp = SAMRecordQueryNameComparator.fileOrderCompare(a, b)?;
        }
        if cmp == 0 && a.getReadPairedFlag() && b.getReadPairedFlag() {
            cmp = b.getFirstOfPairFlag()?.cmp(&a.getFirstOfPairFlag()?) as i32;
        }
        Ok(cmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{SAMReadGroupRecord, SAMTagValue};

    #[test]
    fn a_record_keeps_its_keys_like_transient_attributes() {
        let header = std::sync::Arc::new(SAMFileHeader::new());
        let record = |start| {
            let mut record = SAMRecord::new(header.clone());
            record.setReadName(Some("read"));
            record.setAlignmentStart(start);
            record.setCigarString("4M");
            record
        };
        let comparator = SAMRecordDuplicateComparator::new();
        let compare = |a: &SAMRecord, b: &SAMRecord| comparator.fileOrderCompare(a, b).unwrap();
        let (mut a, b) = (record(10), record(10));
        let before = a.clone();
        assert_eq!(compare(&a, &b), 0);
        // HTSJDK computes the coordinate once. No setter changes it, and a copy made later has it.
        a.setAlignmentStart(30);
        assert_eq!(compare(&a, &b), 0);
        assert_eq!(compare(&a.clone(), &b), 0);
        // A copy made before the first comparison computes its own.
        let mut before = before;
        before.setAlignmentStart(30);
        assert_eq!(compare(&before, &b), 20);
    }

    /// EQH-DUPLICATE-KEYS
    #[test]
    fn a_record_keeps_the_library_number_of_its_first_comparator() {
        let header = |libraries: &[&str]| {
            let mut header = SAMFileHeader::new();
            for library in libraries {
                let mut group = SAMReadGroupRecord::new(*library);
                group.setAttribute("LB", Some(library));
                header.addReadGroup(group).unwrap();
            }
            std::sync::Arc::new(header)
        };
        // "b" has another number in each of them.
        let (one, two) = (header(&["b"]), header(&["a", "b"]));
        let record = || {
            let mut record = SAMRecord::new(two.clone());
            record.setAlignmentStart(10);
            record.setCigarString("4M");
            record
                .setAttribute("RG", SAMTagValue::String("b".into()))
                .unwrap();
            record
        };
        let [one, two] = [one, two.clone()].map(|h| SAMRecordDuplicateComparator::withHeader(&h));
        let (old, new) = (record(), record());
        assert_eq!(one.fileOrderCompare(&old, &old).unwrap(), 0);
        let difference = two.fileOrderCompare(&old, &new).unwrap();
        assert_ne!(difference, 0);
        assert_eq!(one.fileOrderCompare(&old, &new).unwrap(), difference);
    }

    /// EQH-DUPLICATE-KEYS
    #[test]
    fn shared_partial_keys_and_independent_copy() {
        let rec = SAMRecord::new(None);
        let early = rec.clone();
        let stop = || SAMRecordError::IllegalState("no more keys".into());
        let first = rec.init_duplicate_keys(i16::MIN, |keys| {
            keys[1] = Some(i32::MIN);
            Err(stop())
        });
        assert_eq!(first, Err(stop()));
        let shared = rec.clone();
        let keys = Some([Some(-32768), Some(i32::MIN), None]);
        assert_eq!(early.duplicate_keys(), None);
        assert_eq!(shared.duplicate_keys(), keys);
        // The prefix stays.
        let later = shared.init_duplicate_keys(7, |_| unreachable!("the keys are there"));
        assert_eq!(later.ok(), keys);
        assert_eq!(rec.duplicate_keys(), keys);
        assert_eq!(rec.deepCopy().unwrap().duplicate_keys(), None);
        assert_eq!(rec.duplicate_score(), None);
        rec.set_duplicate_score(-17);
        assert_eq!(shared.duplicate_score(), Some(-17));
        assert_eq!(rec.duplicate_keys(), keys);
    }

    /// EQH-DUPLICATE-KEYS
    #[test]
    fn only_the_first_comparison_reports_a_missing_mate_cigar() {
        let header = std::sync::Arc::new(SAMFileHeader::new());
        let record = || {
            let mut record = SAMRecord::new(header.clone());
            record.setReadName(Some("read"));
            record.setFlags(65);
            record.setAlignmentStart(10);
            record.setMateAlignmentStart(20);
            record.setCigarString("4M");
            record
        };
        // The first comparator has to take its lock, the second finds the library in its table.
        for comparator in [
            SAMRecordDuplicateComparator::new(),
            SAMRecordDuplicateComparator::withHeader(&header),
        ] {
            let error =
                |a: &SAMRecord, b: &SAMRecord| comparator.compare(a, b).unwrap_err().to_string();
            let (mut good, bad) = (record(), record());
            good.setAttribute("MC", SAMTagValue::String("4M".into()))
                .unwrap();
            bad.getCigar().unwrap();
            // A copy shares the attributes that the record already has.
            bad.set_duplicate_score(1);
            let copy = bad.clone();
            assert!(error(&good, &bad).contains("Mate CIGAR (Tag MC) not found"));
            // The library and the coordinate of the read stay.
            assert_eq!(
                bad.duplicate_keys().unwrap().map(|k| k.is_some()),
                [true, true, false]
            );
            assert!(error(&good, &bad).contains("Integer.intValue()"));
            assert!(error(&copy, &good).contains("Integer.intValue()"));
        }
    }
}
