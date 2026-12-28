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
use std::{collections::HashMap, sync::Mutex};

type CompareResult<T> = Result<T, SAMRecordError>;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
enum Attr {
    LibraryId,
    ReadCoordinate,
    MateCoordinate,
}

#[derive(Debug)]
struct State {
    ids: HashMap<String, i16>,
    next: i16,
    strategy: ScoringStrategy,
}
impl Default for State {
    fn default() -> Self {
        Self {
            ids: HashMap::new(),
            next: 1,
            strategy: ScoringStrategy::TOTAL_MAPPED_REFERENCE_LENGTH,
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
    fn cache(&mut self, record: &SAMRecord) -> CompareResult<()> {
        if record
            .duplicate_order_key(Attr::LibraryId as usize)
            .is_some()
        {
            return Ok(());
        }
        if self.ids.is_empty() {
            let header=record.getHeader().ok_or_else(||SAMRecordError::NullPointer(
                "Cannot invoke \"htsjdk.samtools.SAMFileHeader.getReadGroups()\" because \"header\" is null".into()))?;
            self.populate([header]);
        }
        let name = record
            .getReadGroup()?
            .and_then(|group| group.getLibrary())
            .unwrap_or(SAMRecordDuplicateComparator::UNKNOWN_LIBRARY_STRING);
        let library = self.library_id(name);
        // Preserve the order of stores, including a partial cache on failure.
        record.set_duplicate_order_key(Attr::LibraryId as usize, i32::from(library));
        let coordinate = if record.getReadNegativeStrandFlag() {
            record.getUnclippedEnd()?
        } else {
            record.getUnclippedStart()?
        };
        record.set_duplicate_order_key(Attr::ReadCoordinate as usize, coordinate);
        let mate = mate_coordinate(record)?;
        record.set_duplicate_order_key(Attr::MateCoordinate as usize, mate);
        Ok(())
    }
}

fn cached(record: &SAMRecord, key: Attr) -> CompareResult<i32> {
    if let Some(n) = record.duplicate_order_key(key as usize) {
        return Ok(n);
    }
    Err(SAMRecordError::NullPointer(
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
#[derive(Debug, Default)]
pub struct SAMRecordDuplicateComparator {
    state: Mutex<State>,
}
impl SAMRecordDuplicateComparator {
    pub const UNKNOWN_LIBRARY_STRING: &'static str = "Unknown Library";
    pub fn new() -> Self {
        Self::default()
    }
    pub fn withHeader(header: &SAMFileHeader) -> Self {
        Self::withHeaders([header])
    }
    pub fn withHeaders<'a>(headers: impl IntoIterator<Item = &'a SAMFileHeader>) -> Self {
        let mut state = State::default();
        state.populate(headers);
        Self {
            state: Mutex::new(state),
        }
    }
    pub fn setScoringStrategy(&self, strategy: ScoringStrategy) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .strategy = strategy;
    }
    fn prepare(&self, a: &SAMRecord, b: &SAMRecord) -> CompareResult<ScoringStrategy> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cache(a)?;
        state.cache(b)?;
        Ok(state.strategy)
    }
    fn compare_keys(
        &self,
        a: &SAMRecord,
        b: &SAMRecord,
        collapse: bool,
        consider_pairing: bool,
    ) -> CompareResult<i32> {
        if a.getHeader().is_none() || b.getHeader().is_none() {
            return Err(SAMRecordError::IllegalArgument(
                "Records must have non-null SAMFileHeaders to be compared".into(),
            ));
        }
        let difference =
            |key: Attr| -> CompareResult<i32> { Ok(cached(a, key)?.wrapping_sub(cached(b, key)?)) };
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
        self.prepare(a, b)?;
        self.compare_keys(a, b, true, false)
    }
}

impl SAMRecordComparator for SAMRecordDuplicateComparator {
    fn fileOrderCompare(&self, a: &SAMRecord, b: &SAMRecord) -> CompareResult<i32> {
        self.prepare(a, b)?;
        self.compare_keys(a, b, false, true)
    }
    fn compare(&self, a: &SAMRecord, b: &SAMRecord) -> CompareResult<i32> {
        let strategy = self.prepare(a, b)?;
        let mut cmp = self.compare_keys(a, b, false, true)?;
        if cmp == 0 {
            cmp = DuplicateScoringStrategy::compareWithMate(a, b, strategy, true)?;
        }
        if cmp == 0 {
            if a.getReadName().is_none() {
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
mod duplicate_order_tests {
    use super::*;

    #[test]
    fn shared_partial_keys_and_independent_copy() {
        let rec = SAMRecord::new(None);
        let early = rec.clone();
        rec.set_duplicate_order_key(Attr::LibraryId as usize, i32::from(i16::MIN));
        let shared = rec.clone();
        assert!(cached(&early, Attr::LibraryId).is_err());
        assert_eq!(cached(&shared, Attr::LibraryId).unwrap(), -32768);
        assert!(cached(&shared, Attr::ReadCoordinate).is_err());
        shared.set_duplicate_order_key(Attr::ReadCoordinate as usize, i32::MIN);
        assert_eq!(cached(&rec, Attr::ReadCoordinate).unwrap(), i32::MIN);
        assert!(cached(&rec, Attr::MateCoordinate).is_err());
        rec.set_duplicate_order_key(Attr::MateCoordinate as usize, i32::MAX);
        assert_eq!(cached(&shared, Attr::MateCoordinate).unwrap(), i32::MAX);
        assert!(cached(&rec.deepCopy().unwrap(), Attr::LibraryId).is_err());
        assert_eq!(rec.duplicate_score(), None);
        rec.set_duplicate_score(-17);
        assert_eq!(shared.duplicate_score(), Some(-17));
        assert_eq!(cached(&rec, Attr::LibraryId).unwrap(), -32768);
    }
}
