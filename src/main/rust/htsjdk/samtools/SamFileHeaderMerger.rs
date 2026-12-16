/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! Merge SAM headers, keeping separate translation tables for every source.
//!
//! The header constructor accepts shared headers. fromOwnedReaders retains
//! the reader collection and supports the older implicit-reader iterator.
//! fromReaders borrows only for construction. Readers without shared header
//! handles use snapshots that preserve the input version and order.
#![allow(non_snake_case)]

use super::{
    util::{SequenceUtil, SequenceUtilError},
    GroupOrder, SAMAttributeError, SAMFileHeader, SAMProgramRecord, SAMReadGroupRecord,
    SAMRecordError, SAMSequenceDictionary, SamReadIterator, SamReader, SamReaderError, SortOrder,
};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
};

#[derive(Debug)]
pub enum SamMergeError {
    Sam(String),
    Sequence(SequenceUtilError),
    Reader(Box<SamReaderError>),
    Record(SAMRecordError),
    EmptyInputs,
}
type Result<T> = std::result::Result<T, SamMergeError>;
impl SamMergeError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Sam(_) => "htsjdk.samtools.SAMException",
            Self::Sequence(e) => e.className(),
            Self::Reader(e) => e.className(),
            Self::Record(e) => e.className(),
            Self::EmptyInputs => "java.lang.IllegalArgumentException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::EmptyInputs => None,
            Self::Reader(e) => e.getMessage(),
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            _ => Some(self.to_string()),
        }
    }
    fn null(message: &str) -> Self {
        Self::Record(SAMRecordError::NullPointer(message.to_owned()))
    }
}
impl fmt::Display for SamMergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sam(s) => f.write_str(s),
            Self::Sequence(e) => fmt::Display::fmt(e, f),
            Self::Reader(e) => fmt::Display::fmt(e, f),
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::EmptyInputs => f.write_str(self.className()),
        }
    }
}
impl std::error::Error for SamMergeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sequence(e) => Some(e),
            Self::Reader(e) => Some(e.as_ref()),
            Self::Record(e) => Some(e),
            _ => None,
        }
    }
}
impl From<SamReaderError> for SamMergeError {
    fn from(e: SamReaderError) -> Self {
        Self::Reader(Box::new(e))
    }
}
impl From<SAMRecordError> for SamMergeError {
    fn from(e: SAMRecordError) -> Self {
        Self::Record(e)
    }
}
impl From<SAMAttributeError> for SamMergeError {
    fn from(e: SAMAttributeError) -> Self {
        Self::Record(e.into())
    }
}

type Header = Arc<SAMFileHeader>;
type Translation = HashMap<String, String>;
type Origin<T> = (usize, T);

/// A header-only merger has no retained readers. The owned constructor keeps
/// each input reader in its original type, including borrowed stream lifetimes.
pub struct SamFileHeaderMerger<R = ()> {
    state: Arc<MergeState>,
    pub(super) retained: Option<ReaderCollection<R>>,
}

// These accessors preserve the input lifetime of custom SamReader types
// without introducing it into the header-only constructor.
pub(super) struct ReaderCollection<R> {
    pub(super) readers: Vec<R>,
    pub(super) header: fn(&R) -> Option<&SAMFileHeader>,
    pub(super) open:
        for<'a> fn(&'a mut R) -> std::result::Result<SamReadIterator<'a>, SamReaderError>,
}

struct MergeState {
    merged: Header,
    inputs: Vec<Header>,
    headers: Vec<Header>,
    identity: HashMap<usize, usize>,
    snapshots: HashSet<usize>,
    sequence_ids: Option<Vec<HashMap<i32, i32>>>,
    read_groups: Groups,
    programs: Groups,
}

impl SamFileHeaderMerger {
    pub fn new(
        sort_order: SortOrder,
        headers: impl IntoIterator<Item = Header>,
        merge_dictionaries: bool,
    ) -> Result<Self> {
        Self::build(
            sort_order,
            headers.into_iter().collect(),
            merge_dictionaries,
            HashSet::new(),
        )
    }
    fn build(
        sort_order: SortOrder,
        inputs: Vec<Header>,
        merge_dictionaries: bool,
        snapshots: HashSet<usize>,
    ) -> Result<Self> {
        let mut headers = Vec::new();
        let mut identity = HashMap::with_capacity(inputs.len());
        for (idx, header) in inputs.iter().enumerate() {
            header.hashCode().map_err(SamMergeError::null)?;
            identity.insert(Arc::as_ptr(header) as usize, idx);
            if !headers.contains(header) {
                headers.push(header.clone());
            }
        }
        let mut merged = SAMFileHeader::new();
        let mut sequence_ids = None;
        if let Some(first) = inputs.first() {
            let dictionary = first.getSequenceDictionary();
            let assertion = inputs.iter().skip(1).try_for_each(|h| {
                SequenceUtil::assertSequenceDictionariesEqual(dictionary, h.getSequenceDictionary())
            });
            match assertion {
                Ok(()) => merged.setSequenceDictionary(dictionary.clone()),
                Err(SequenceUtilError::Dictionaries(_)) if merge_dictionaries => {
                    let combined = merge_dictionaries_in_order(&inputs)?;
                    sequence_ids = Some(
                        inputs
                            .iter()
                            .map(|header| {
                                header
                                    .getSequenceDictionary()
                                    .getSequences()
                                    .iter()
                                    .map(|r| {
                                        (
                                            r.getSequenceIndex(),
                                            combined.getSequenceIndex(r.getSequenceName()),
                                        )
                                    })
                                    .collect()
                            })
                            .collect(),
                    );
                    merged.setSequenceDictionary(combined);
                }
                Err(e) => return Err(SamMergeError::Sequence(e)),
            }
        }
        let mut programs = Groups::new(inputs.len());
        let records = merge_programs(&inputs, &mut programs)?;
        for record in records {
            merged
                .addProgramRecord(record)
                .map_err(SamMergeError::Sam)?;
        }
        let mut read_groups = Groups::new(inputs.len());
        let groups = collect_records(&inputs, "RG", SAMFileHeader::getReadGroups)?;
        let mut assigned = Assigned::default();
        let mut result = assigned.merge(&groups, &mut read_groups);
        sort_ids(&mut result);
        merged.setReadGroups(result);
        merged.setGroupOrder(GroupOrder::none);
        merged.setSortOrder(sort_order);
        for header in &inputs {
            for comment in header.getComments() {
                merged.addComment(comment);
            }
        }
        Ok(Self {
            state: Arc::new(MergeState {
                merged: Arc::new(merged),
                inputs,
                headers,
                identity,
                snapshots,
                sequence_ids,
                read_groups,
                programs,
            }),
            retained: None,
        })
    }

    /// Borrow the readers to build the header. Supply those readers to
    /// MergingSamRecordIterator::fromReaders when starting the merge.
    pub fn fromReaders<'input, R: SamReader<'input>>(
        readers: &[R],
        sort_order: SortOrder,
        merge_dictionaries: bool,
    ) -> Result<Self> {
        let mut headers = Vec::with_capacity(readers.len());
        let mut snapshots = HashSet::new();
        for (i, reader) in readers.iter().enumerate() {
            if let Some(header) = reader.getSharedFileHeader() {
                headers.push(header);
            } else {
                let header = reader
                    .getFileHeader()
                    .ok_or_else(|| SamReaderError::illegal_state("File reader is closed"))?;
                headers.push(snapshot(header)?);
                snapshots.insert(i);
            }
        }
        Self::build(sort_order, headers, merge_dictionaries, snapshots)
    }

    /// Retain the actual readers, including distinct readers with equal
    /// headers. Their iterators are opened only when the merge starts.
    pub fn fromOwnedReaders<'input, R: SamReader<'input>>(
        readers: Vec<R>,
        sort_order: SortOrder,
        merge_dictionaries: bool,
    ) -> Result<SamFileHeaderMerger<R>> {
        let merger = Self::fromReaders(&readers, sort_order, merge_dictionaries)?;
        Ok(SamFileHeaderMerger {
            state: merger.state,
            retained: Some(ReaderCollection {
                readers,
                header: |r| r.getFileHeader(),
                open: |r| r.iterator(),
            }),
        })
    }
    /// HTSJDK uses an unpadded, uppercase suffix. Negative values give an
    /// empty string even though the public Java method name suggests digits.
    pub fn positiveFourDigitBase36Str(mut value: i32) -> String {
        if value == 0 {
            return "0".to_owned();
        }
        let mut chars = Vec::with_capacity(7);
        while value > 0 {
            chars.push((b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[(value % 36) as usize]) as char);
            value /= 36;
        }
        chars.into_iter().rev().collect()
    }
}

impl<R> SamFileHeaderMerger<R> {
    /// Header-only and borrowed constructors have no retained collection.
    pub fn getReaders(&self) -> Option<&[R]> {
        self.retained.as_ref().map(|set| set.readers.as_slice())
    }
    /// Changes here affect subsequent implicit merges. The original header
    /// and its translation tables are fixed at construction.
    pub fn getReadersMut(&mut self) -> Option<&mut Vec<R>> {
        self.retained.as_mut().map(|set| &mut set.readers)
    }
    pub fn intoReaders(self) -> Option<Vec<R>> {
        self.retained.map(|set| set.readers)
    }
    pub(super) fn header_view(&self) -> SamFileHeaderMerger {
        SamFileHeaderMerger {
            state: self.state.clone(),
            retained: None,
        }
    }
    pub fn getMergedHeader(&self) -> &SAMFileHeader {
        &self.state.merged
    }
    pub fn sharedHeader(&self) -> Header {
        self.state.merged.clone()
    }
    /// Distinct headers in first-seen order, following LinkedHashSet equality.
    pub fn getHeaders(&self) -> &[Header] {
        &self.state.headers
    }
    /// All inputs, including equal headers owned by different readers.
    pub fn sourceHeaders(&self) -> &[Header] {
        &self.state.inputs
    }
    pub fn hasMergedSequenceDictionary(&self) -> bool {
        self.state.sequence_ids.is_some()
    }
    pub fn hasProgramGroupCollisions(&self) -> bool {
        self.state.programs.collisions
    }
    pub fn hasReadGroupCollisions(&self) -> bool {
        self.state.read_groups.collisions
    }

    pub(super) fn input_index(&self, header: &SAMFileHeader) -> Option<usize> {
        let key = std::ptr::from_ref(header) as usize;
        self.state.identity.get(&key).copied().or_else(|| {
            self.state
                .snapshots
                .iter()
                .copied()
                .filter(|&i| self.state.inputs[i].as_ref() == header)
                .min()
        })
    }
    pub(super) fn find_equivalent(&self, header: &SAMFileHeader) -> Option<usize> {
        self.state.inputs.iter().position(|h| h.as_ref() == header)
    }
    pub(super) fn translated_read_group(
        &self,
        index: Option<usize>,
        original: &str,
    ) -> Result<Option<&str>> {
        self.state.read_groups.lookup(index, original)
    }
    pub(super) fn translated_program(
        &self,
        index: Option<usize>,
        original: &str,
    ) -> Result<Option<&str>> {
        self.state.programs.lookup(index, original)
    }
    pub fn getReadGroupId(&self, header: &SAMFileHeader, original: &str) -> Result<Option<&str>> {
        self.translated_read_group(self.input_index(header), original)
    }
    pub fn getReadGroupIdForReader<'input>(
        &self,
        reader: &(impl SamReader<'input> + ?Sized),
        original: &str,
    ) -> Result<Option<&str>> {
        self.translated_read_group(
            reader.getFileHeader().and_then(|h| self.input_index(h)),
            original,
        )
    }
    pub fn getProgramGroupIdForReader<'input>(
        &self,
        reader: &(impl SamReader<'input> + ?Sized),
        original: &str,
    ) -> Result<Option<&str>> {
        self.translated_program(
            reader.getFileHeader().and_then(|h| self.input_index(h)),
            original,
        )
    }
    pub fn getMergedSequenceIndexForReader<'input>(
        &self,
        reader: &(impl SamReader<'input> + ?Sized),
        old_index: i32,
    ) -> Result<i32> {
        let header = reader.getFileHeader().ok_or_else(|| {
            SamMergeError::Sam("No sequence dictionary mapping available for header: null".into())
        })?;
        self.getMergedSequenceIndex(header, old_index)
    }
    pub fn getProgramGroupId(
        &self,
        header: &SAMFileHeader,
        original: &str,
    ) -> Result<Option<&str>> {
        self.translated_program(self.input_index(header), original)
    }
    pub fn getMergedSequenceIndex(&self, header: &SAMFileHeader, old_index: i32) -> Result<i32> {
        let table = self
            .state
            .sequence_ids
            .as_ref()
            .and_then(|all| self.input_index(header).map(|i| &all[i]))
            .ok_or_else(|| {
                SamMergeError::Sam(format!(
                    "No sequence dictionary mapping available for header: {header}"
                ))
            })?;
        table.get(&old_index).copied().ok_or_else(|| {
            SamMergeError::Sam(format!(
                "No mapping for reference index {old_index} from header: {header}"
            ))
        })
    }
}

fn snapshot(h: &SAMFileHeader) -> Result<Header> {
    let mut result = SAMFileHeader::withSequenceDictionary(h.getSequenceDictionary().clone());
    result
        .setAttribute(SAMFileHeader::VERSION_TAG, None)
        .map_err(SamMergeError::null)?;
    for (key, value) in h.getAttributes() {
        result
            .setAttribute(key, Some(value))
            .map_err(SamMergeError::null)?;
    }
    result.setReadGroups(h.getReadGroups().iter().cloned());
    result.setProgramRecords(h.getProgramRecords().iter().cloned());
    result.setComments(h.getComments());
    result.setValidationErrors(h.getValidationErrors().iter().cloned());
    Ok(Arc::new(result))
}

/// Place a run of unseen sequences immediately before the next known
/// sequence. Previously known sequences must occur in the original order.
fn merge_dictionaries_in_order(headers: &[Header]) -> Result<SAMSequenceDictionary> {
    let mut combined = SAMSequenceDictionary::new();
    for header in headers {
        let prior = combined.getSequences();
        let positions = prior
            .iter()
            .enumerate()
            .map(|(index, r)| (r.getSequenceName(), index))
            .collect::<HashMap<_, _>>();
        let mut order = Vec::new();
        let mut pending = Vec::new();
        let mut next = 0;
        for sequence in header.getSequenceDictionary().getSequences() {
            let Some(&location) = positions.get(&sequence.getSequenceName()) else {
                pending.push(sequence.clone());
                continue;
            };
            if location < next {
                let current = sequence.getSequenceName().unwrap_or("null");
                let previous = prior[next - 1].getSequenceName().unwrap_or("null");
                return Err(SamMergeError::Sam(format!("Cannot merge sequence dictionaries because sequence {current} and {previous} are in different orders in two input sequence dictionaries.")));
            }
            order.extend_from_slice(&prior[next..location]);
            order.append(&mut pending);
            order.push(prior[location].clone());
            next = location + 1;
        }
        order.extend_from_slice(&prior[next..]);
        order.append(&mut pending);
        combined = SAMSequenceDictionary::fromSequences(order).map_err(SamMergeError::Sam)?;
    }
    Ok(combined)
}

struct Groups {
    translations: Vec<Translation>,
    collisions: bool,
}
impl Groups {
    fn new(size: usize) -> Self {
        Self {
            translations: vec![Translation::new(); size],
            collisions: false,
        }
    }
    fn lookup(&self, index: Option<usize>, id: &str) -> Result<Option<&str>> {
        let table=index.map(|i|&self.translations[i]).filter(|table|!table.is_empty()).ok_or_else(||
            SamMergeError::null(r#"Cannot invoke "java.util.Map.get(Object)" because the return value of "java.util.Map.get(Object)" is null"#))?;
        Ok(table.get(id).map(String::as_str))
    }
}
trait Identified: Clone + PartialEq {
    fn id(&self) -> Option<&str>;
    fn renamed(&self, id: &str) -> Self;
}
impl Identified for SAMReadGroupRecord {
    fn id(&self) -> Option<&str> {
        self.getId()
    }
    fn renamed(&self, id: &str) -> Self {
        Self::copyWithId(id, self)
    }
}
impl Identified for SAMProgramRecord {
    fn id(&self) -> Option<&str> {
        self.getId()
    }
    fn renamed(&self, id: &str) -> Self {
        Self::copyWithId(id, self)
    }
}
fn sort_ids<T: Identified>(records: &mut [T]) {
    records.sort_by(|a, b| {
        a.id()
            .unwrap_or_default()
            .encode_utf16()
            .cmp(b.id().unwrap_or_default().encode_utf16())
    });
}
fn collect_records<T: Identified>(
    headers: &[Header],
    kind: &str,
    get: fn(&SAMFileHeader) -> &[T],
) -> Result<Vec<Origin<T>>> {
    let mut result = Vec::new();
    for (n, h) in headers.iter().enumerate() {
        let mut ids = HashSet::new();
        for record in get(h) {
            let id = record
                .id()
                .ok_or_else(|| SamMergeError::null("Header record ID is null"))?;
            if !ids.insert(id) {
                return Err(SamMergeError::Sam(format!(
                    "Input file: {h} contains more than one {kind} with the same id ({id})"
                )));
            }
            result.push((n, record.clone()));
        }
    }
    Ok(result)
}

#[derive(Default)]
struct Assigned {
    taken: HashSet<String>,
    counter: i32,
}
impl Assigned {
    fn assign(&mut self, original: &str, groups: &mut Groups) -> String {
        if self.taken.insert(original.to_owned()) {
            self.counter = self.counter.wrapping_add(1);
            return original.to_owned();
        }
        groups.collisions = true;
        loop {
            let suffix = SamFileHeaderMerger::positiveFourDigitBase36Str(self.counter);
            self.counter = self.counter.wrapping_add(1);
            let candidate = format!("{original}.{suffix}");
            if self.taken.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
    /// Preserve both levels of insertion order: first by original ID,
    /// then by the first appearance of each distinct attribute set.
    fn merge<T: Identified>(&mut self, input: &[Origin<T>], groups: &mut Groups) -> Vec<T> {
        let mut positions = HashMap::new();
        let mut by_id: Vec<Vec<(&T, Vec<usize>)>> = Vec::new();
        for (source, record) in input {
            let i = *positions.entry(record.id()).or_insert_with(|| {
                by_id.push(Vec::new());
                by_id.len() - 1
            });
            let matches = &mut by_id[i];
            if let Some((_, indices)) = matches.iter_mut().find(|(r, _)| *r == record) {
                indices.push(*source);
            } else {
                matches.push((record, vec![*source]));
            }
        }
        let mut result = Vec::new();
        for records in by_id {
            for (record, sources) in records {
                let id = record.id().unwrap_or_default();
                let new_id = self.assign(id, groups);
                for i in sources {
                    groups.translations[i].insert(id.to_owned(), new_id.clone());
                }
                result.push(record.renamed(&new_id));
            }
        }
        result
    }
}

fn merge_programs(headers: &[Header], groups: &mut Groups) -> Result<Vec<SAMProgramRecord>> {
    let records = collect_records(headers, "PG", SAMFileHeader::getProgramRecords)?;
    let (mut current, mut pending): (Vec<_>, Vec<_>) = records
        .into_iter()
        .partition(|(_, pg)| pg.getPreviousProgramGroupId().is_none());
    let mut result = Vec::new();
    let mut assigned = Assigned::default();
    while !current.is_empty() {
        result.extend(assigned.merge(&current, groups));
        let mut processed = HashSet::new();
        for (source, record) in current {
            let old = record.getId().unwrap_or_default();
            if let Some(id) = groups.translations[source].get(old) {
                processed.insert((source, id.as_str()));
            }
        }
        current = Vec::new();
        let mut rest = Vec::new();
        for (source, mut record) in pending {
            let map = &groups.translations[source];
            if let Some(new_id) = record.getId().and_then(|id| map.get(id)) {
                record = record.renamed(new_id);
            }
            if let Some(new_id) = record
                .getPreviousProgramGroupId()
                .and_then(|pp| map.get(pp))
            {
                record.setPreviousProgramGroupId(Some(new_id.as_str()));
            }
            if record
                .getPreviousProgramGroupId()
                .is_some_and(|pp| processed.contains(&(source, pp)))
            {
                current.push((source, record));
            } else {
                rest.push((source, record));
            }
        }
        pending = rest;
    }
    if !pending.is_empty() {
        use std::fmt::Write;
        let mut message = format!(
            "{} program groups weren't processed. Do their PP ids point to existing PGs? \n",
            pending.len()
        );
        for (_, record) in pending {
            let _ = writeln!(
                message,
                "@PG ID:{} PN:{} PP:{}",
                record.getId().unwrap_or("null"),
                record.getProgramName().unwrap_or("null"),
                record.getPreviousProgramGroupId().unwrap_or("null")
            );
        }
        return Err(SamMergeError::Sam(message));
    }
    sort_ids(&mut result);
    Ok(result)
}
