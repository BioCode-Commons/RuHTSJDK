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

//! Ordered SAM sequence records indexed by both primary names and aliases.
//!
//! The dictionary owns its records. Replacing the sequence list rebuilds
//! the lookup table from primary names and AN tags, dropping aliases added
//! only to the table. Equality compares records in order and ignores those
//! lookup-only aliases.
#![allow(non_snake_case)]

use super::{
    util::{Interval, ListMap},
    SAMSequenceRecord,
};
use crate::htsjdk::beta::plugin::HtsHeader;
use md5::{Digest, Md5};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, Mutex, RwLock, Weak,
    },
};

// A codec needs only the lookup keys and lengths. Do not keep the full header
// alive or lock it while user callbacks run.
type Names = HashMap<Arc<str>, Arc<AtomicI32>>;
#[derive(Clone, Debug)]
pub(crate) struct SequenceView(Arc<RwLock<Names>>);
impl SequenceView {
    pub(crate) fn lookup(&self, name: &str) -> Option<(Arc<str>, i32)> {
        let names = self.0.read().unwrap_or_else(|e| e.into_inner());
        let (key, length) = names.get_key_value(name)?;
        Some((key.clone(), length.load(Ordering::Relaxed)))
    }
}

// A CRAM indexer reads a reference length when its first slice is seen.
// Keep untouched lengths inline. Only a mutable record borrow needs the
// same live length cell already used by the interval decoder.
#[derive(Debug)]
enum SequenceLength {
    Fixed(i32),
    Shared(Arc<AtomicI32>),
}

pub(super) struct IndexLengths(Arc<RwLock<HeaderView>>);
impl IndexLengths {
    pub(super) fn get(&self, index: i32) -> Option<i32> {
        let state = self.0.read().unwrap_or_else(|e| e.into_inner());
        Some(match state.lengths.as_ref()?.get(index as usize)? {
            SequenceLength::Fixed(length) => *length,
            SequenceLength::Shared(cell) => cell.load(Ordering::Relaxed),
        })
    }
}

// A filter looks up a reference only when advancing to its interval.
// Track only requested names, including names absent at construction.
// The view outlives the header when necessary, without retaining its records.
#[derive(Debug, Default)]
struct HeaderView {
    named: HashMap<String, usize>,
    unnamed: Option<usize>,
    indices: Vec<Option<Arc<AtomicI32>>>,
    lengths: Option<Vec<SequenceLength>>,
}

impl HeaderView {
    fn slot(&self, name: Option<&str>) -> Option<usize> {
        match name {
            Some(name) => self.named.get(name).copied(),
            None => self.unnamed,
        }
    }

    fn track(&mut self, dictionary: &SAMSequenceDictionary, name: Option<&str>) -> usize {
        if let Some(i) = self.slot(name) {
            return i;
        }
        let i = self.indices.len();
        self.indices.push(
            dictionary
                .getSequence(name)
                .map(SAMSequenceRecord::publish_index),
        );
        match name {
            Some(name) => {
                self.named.insert(name.to_owned(), i);
            }
            None => self.unnamed = Some(i),
        }
        i
    }

    fn refresh(&mut self, dictionary: &SAMSequenceDictionary) {
        if self.lengths.is_some() {
            self.lengths = Some(dictionary.fixed_lengths());
        }
        for (name, &i) in &self.named {
            self.indices[i] = dictionary
                .getSequence(name.as_str())
                .map(SAMSequenceRecord::publish_index);
        }
        if let Some(i) = self.unnamed {
            self.indices[i] = dictionary
                .getSequence(None)
                .map(SAMSequenceRecord::publish_index);
        }
    }

    fn update(&mut self, name: Option<&str>, record: &SAMSequenceRecord) {
        if let Some(i) = self.slot(name) {
            self.indices[i] = Some(record.publish_index());
        }
    }
}

pub(super) struct FilterIntervals {
    names: Arc<RwLock<HeaderView>>,
    pending: std::vec::IntoIter<(usize, i32, i32)>,
}

impl Iterator for FilterIntervals {
    type Item = (i32, i32, i32);

    fn next(&mut self) -> Option<Self::Item> {
        let (slot, start, end) = self.pending.next()?;
        let names = self.names.read().unwrap_or_else(|e| e.into_inner());
        let index = names.indices[slot]
            .as_ref()
            .map_or(SAMSequenceRecord::UNAVAILABLE_SEQUENCE_INDEX, |value| {
                value.load(Ordering::Relaxed)
            });
        Some((index, start, end))
    }
}

#[derive(Debug, Default)]
pub struct SAMSequenceDictionary {
    sequences: Vec<SAMSequenceRecord>,
    names: HashMap<String, usize>,
    unnamed: Option<usize>,
    view: Weak<RwLock<Names>>,
    observers: Mutex<Weak<RwLock<HeaderView>>>,
}
impl Clone for SAMSequenceDictionary {
    fn clone(&self) -> Self {
        Self {
            sequences: self.sequences.clone(),
            names: self.names.clone(),
            unnamed: self.unnamed,
            view: Weak::new(),
            observers: Mutex::default(),
        }
    }
}

impl HtsHeader for SAMSequenceDictionary {}
impl PartialEq for SAMSequenceDictionary {
    fn eq(&self, other: &Self) -> bool {
        self.sequences == other.sequences
    }
}
impl Eq for SAMSequenceDictionary {}

impl SAMSequenceDictionary {
    pub const DEFAULT_DICTIONARY_EQUAL_TAG: &'static [&'static str] = &[
        SAMSequenceRecord::MD5_TAG,
        SAMSequenceRecord::SEQUENCE_LENGTH_TAG,
    ];

    pub fn new() -> Self {
        Self::default()
    }
    pub fn fromSequences(
        records: impl IntoIterator<Item = SAMSequenceRecord>,
    ) -> Result<Self, String> {
        let mut dictionary = Self::new();
        dictionary.setSequences(records)?;
        Ok(dictionary)
    }
    fn header_view(&self) -> Arc<RwLock<HeaderView>> {
        let mut slot = self.observers.lock().unwrap_or_else(|e| e.into_inner());
        slot.upgrade().unwrap_or_else(|| {
            let view = Arc::new(RwLock::new(HeaderView::default()));
            *slot = Arc::downgrade(&view);
            view
        })
    }
    fn fixed_lengths(&self) -> Vec<SequenceLength> {
        self.sequences
            .iter()
            .map(|record| SequenceLength::Fixed(record.getSequenceLength()))
            .collect()
    }
    pub(super) fn index_lengths(&self) -> IndexLengths {
        let view = self.header_view();
        view.write()
            .unwrap_or_else(|e| e.into_inner())
            .lengths
            .get_or_insert_with(|| self.fixed_lengths());
        IndexLengths(view)
    }
    pub(super) fn filter_intervals(&self, intervals: &[Interval]) -> Option<FilterIntervals> {
        if intervals.is_empty() {
            return None;
        }
        let view = self.header_view();
        let mut names = view.write().unwrap_or_else(|e| e.into_inner());
        // Adjacent intervals on the same contig share one late-bound slot.
        let mut pending = Vec::with_capacity(intervals.len());
        for run in intervals.chunk_by(|a, b| a.getContig() == b.getContig()) {
            let slot = names.track(self, run[0].getContig());
            pending.extend(run.iter().map(|i| (slot, i.getStart(), i.getEnd())));
        }
        drop(names);
        Some(FilterIntervals {
            names: view,
            pending: pending.into_iter(),
        })
    }

    fn active_view(&mut self) -> Option<Arc<RwLock<HeaderView>>> {
        self.observers
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .upgrade()
    }

    pub(super) fn inherit_filters(&mut self, previous: &mut Self) {
        if let Some(view) = previous.active_view() {
            view.write()
                .unwrap_or_else(|e| e.into_inner())
                .refresh(self);
            self.observers = Mutex::new(Arc::downgrade(&view));
        }
    }

    pub(crate) fn interval_view(&mut self) -> SequenceView {
        if let Some(view) = self.view.upgrade() {
            return SequenceView(view);
        }
        let mut map = Names::with_capacity(self.names.len());
        for (name, &i) in &self.names {
            let record = &mut self.sequences[i];
            let key = record
                .sharedSequenceName()
                .filter(|k| k.as_ref() == name)
                .cloned()
                .unwrap_or_else(|| Arc::from(name.as_str()));
            map.insert(key, record.publish_length());
        }
        let view = SequenceView(Arc::new(RwLock::new(map)));
        self.view = Arc::downgrade(&view.0);
        view
    }
    pub fn getSequences(&self) -> &[SAMSequenceRecord] {
        &self.sequences
    }

    fn position(&self, name: Option<&str>) -> Option<usize> {
        match name {
            Some(s) => self.names.get(s).copied(),
            None => self.unnamed,
        }
    }
    pub fn getSequence<'a>(&self, name: impl Into<Option<&'a str>>) -> Option<&SAMSequenceRecord> {
        self.position(name.into())
            .and_then(|i| self.sequences.get(i))
    }
    pub fn getSequenceByIndex(&self, index: i32) -> Option<&SAMSequenceRecord> {
        self.sequences.get(index as usize)
    }
    /// Direct edits to a record's AN field do not re-index the dictionary.
    /// Use addAlternativeSequenceName to change both in a single operation.
    pub fn getSequenceMut<'a>(
        &mut self,
        name: impl Into<Option<&'a str>>,
    ) -> Option<&mut SAMSequenceRecord> {
        let i = self.position(name.into())?;
        self.getSequenceByIndexMut(i as i32)
    }
    pub fn getSequenceByIndexMut(&mut self, index: i32) -> Option<&mut SAMSequenceRecord> {
        let view = self.active_view();
        let record = self.sequences.get_mut(index as usize)?;
        if let Some(view) = view {
            let mut state = view.write().unwrap_or_else(|e| e.into_inner());
            if let Some(lengths) = &mut state.lengths {
                lengths[index as usize] = SequenceLength::Shared(record.publish_length());
            }
        }
        Some(record)
    }
    pub fn getSequenceIndex<'a>(&self, name: impl Into<Option<&'a str>>) -> i32 {
        self.getSequence(name).map_or(
            SAMSequenceRecord::UNAVAILABLE_SEQUENCE_INDEX,
            SAMSequenceRecord::getSequenceIndex,
        )
    }
    pub fn size(&self) -> i32 {
        self.sequences.len() as i32
    }
    pub fn isEmpty(&self) -> bool {
        self.sequences.is_empty()
    }
    pub fn getReferenceLength(&self) -> i64 {
        self.sequences
            .iter()
            .map(|s| i64::from(s.getSequenceLength()))
            .sum()
    }

    /// Reset before validating the replacement. As in HTSJDK a failure
    /// leaves the accepted prefix of the new list visible.
    pub fn setSequences(
        &mut self,
        records: impl IntoIterator<Item = SAMSequenceRecord>,
    ) -> Result<(), String> {
        self.sequences.clear();
        self.names.clear();
        self.unnamed = None;
        if let Some(view) = self.active_view() {
            let mut state = view.write().unwrap_or_else(|e| e.into_inner());
            state.indices.fill(None);
            if let Some(lengths) = &mut state.lengths {
                lengths.clear();
            }
        }
        if let Some(view) = self.view.upgrade() {
            view.write().unwrap_or_else(|e| e.into_inner()).clear();
        }
        for record in records {
            self.addSequence(record)?;
        }
        Ok(())
    }
    /// The primary record is added before validating its aliases. An alias
    /// collision does not undo the primary insertion or earlier aliases.
    pub fn addSequence(&mut self, mut record: SAMSequenceRecord) -> Result<(), String> {
        if self.position(record.getSequenceName()).is_some() {
            return Err(format!(
                "Cannot add sequence that already exists in SAMSequenceDictionary: {}",
                record.getSequenceName().unwrap_or("null")
            ));
        }
        let i = self.sequences.len();
        record.setSequenceIndex(i as i32);
        match record.getSequenceName() {
            Some(name) => {
                self.names.insert(name.to_owned(), i);
            }
            None => self.unnamed = Some(i),
        }
        if let Some(view) = self.view.upgrade() {
            if let Some(name) = record.sharedSequenceName().cloned() {
                view.write()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(name, record.publish_length());
            }
        }
        if let Some(view) = self.active_view() {
            let mut state = view.write().unwrap_or_else(|e| e.into_inner());
            state.update(record.getSequenceName(), &record);
            if let Some(lengths) = &mut state.lengths {
                lengths.push(SequenceLength::Fixed(record.getSequenceLength()));
            }
        }
        self.sequences.push(record);
        if self.sequences[i].hasAlternativeSequenceNames() {
            let source = self.sequences[i].getSequenceName().map(str::to_owned);
            let aliases = self.sequences[i]
                .getAlternativeSequenceNames()
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            for alias in aliases {
                self.addSequenceAlias(source.as_deref(), alias.as_str())?;
            }
        }
        Ok(())
    }

    /// Register a lookup-only alias, without changing the record's AN field.
    pub fn addSequenceAlias<'a, 'b>(
        &mut self,
        original: impl Into<Option<&'a str>>,
        alias: impl Into<Option<&'b str>>,
    ) -> Result<&mut SAMSequenceRecord, String> {
        let original = original.into().ok_or("original name cannot be null")?;
        let alias = alias.into().ok_or("alt name cannot be null")?;
        let i = self
            .names
            .get(original)
            .copied()
            .ok_or_else(|| format!("Sequence {original} doesn't exist in dictionary."))?;
        if original != alias {
            if let Some(&other) = self.names.get(alias) {
                if self.sequences[i] != self.sequences[other] {
                    return Err(format!(
                        "Alias {alias} for {} was already set to {}",
                        self.sequences[i],
                        self.sequences[other].getSequenceName().unwrap_or("null")
                    ));
                }
            } else {
                self.names.insert(alias.to_owned(), i);
                if let Some(view) = self.active_view() {
                    view.write()
                        .unwrap_or_else(|e| e.into_inner())
                        .update(Some(alias), &self.sequences[i]);
                }
                if let Some(view) = self.view.upgrade() {
                    view.write()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(Arc::from(alias), self.sequences[i].publish_length());
                }
            }
        }
        Ok(self
            .getSequenceByIndexMut(i as i32)
            .expect("existing sequence"))
    }
    /// HTSJDK registers the alias before the AN tag's syntax check. A rejected
    /// name can consequently still resolve through getSequence.
    pub fn addAlternativeSequenceName<'a, 'b>(
        &mut self,
        original: impl Into<Option<&'a str>>,
        alias: impl Into<Option<&'b str>>,
    ) -> Result<&mut SAMSequenceRecord, String> {
        let alias = alias.into();
        let record = self.addSequenceAlias(original, alias)?;
        record.addAlternativeSequenceName(alias.ok_or("alt name cannot be null")?)?;
        Ok(record)
    }

    fn mismatch(&self, other: &Self) -> Result<Option<String>, String> {
        if std::ptr::eq(self, other) {
            return Ok(None);
        }
        for (expected, found) in self.sequences.iter().zip(&other.sequences) {
            if !found.isSameSequence(Some(expected))? {
                return Ok(Some(format!(
                    "{found} was found when {expected} was expected"
                )));
            }
        }
        let extra = self
            .sequences
            .get(other.sequences.len())
            .or_else(|| other.sequences.get(self.sequences.len()));
        Ok(extra.map(|r| format!("{r} is present in only one dictionary")))
    }
    pub fn assertSameDictionary(&self, other: &Self) -> Result<(), String> {
        if let Some(reason) = self.mismatch(other)? {
            return Err(format!("SAM dictionaries are not the same: {reason}."));
        }
        Ok(())
    }
    pub fn isSameDictionary(&self, other: Option<&Self>) -> Result<bool, String> {
        let Some(other) = other else { return Ok(false) };
        Ok(self.mismatch(other)?.is_none())
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        self.sequences
            .iter()
            .fold(1i32, |h, r| h.wrapping_mul(31).wrapping_add(r.hashCode()))
    }

    /// Recomputed on each call, using M5 when present, or name immediately
    /// followed by decimal length otherwise. Separators depend on the stored
    /// sequence index, including any edits made after insertion.
    pub fn md5(&self) -> Result<String, &'static str> {
        if self.isEmpty() {
            return Ok(String::new());
        }
        let mut digest = Md5::new();
        for record in &self.sequences {
            if record.getSequenceIndex() > 0 {
                digest.update(b" ");
            }
            if let Some(md5) = record.getMd5() {
                digest.update(md5.as_bytes());
            } else {
                let name=record.getSequenceName().ok_or("java.lang.NullPointerException: Cannot invoke \"String.getBytes()\" because the return value of \"htsjdk.samtools.SAMSequenceRecord.getSequenceName()\" is null")?;
                digest.update(name.as_bytes());
                digest.update(record.getSequenceLength().to_string().as_bytes());
            }
        }
        Ok(format!("{:032x}", digest.finalize()))
    }
    pub fn toString(&self) -> Result<String, &'static str> {
        Ok(format!(
            "SAMSequenceDictionary:( sequences:{} length:{}  md5:{})",
            self.size(),
            self.getReferenceLength(),
            self.md5()?
        ))
    }

    pub fn mergeDictionaries(first: &Self, second: &Self, tags: &[&str]) -> Result<Self, String> {
        Self::mergeDictionariesWithWarnings(first, second, tags, |_| {})
    }
    /// Merge attributes into a fresh dictionary with identical primary
    /// names in identical order. For optional conflicts the first dictionary
    /// wins and the supplied callback receives the upstream warning text.
    pub fn mergeDictionariesWithWarnings(
        first: &Self,
        second: &Self,
        tags: &[&str],
        mut warn: impl FnMut(&str),
    ) -> Result<Self, String> {
        if !Self::DEFAULT_DICTIONARY_EQUAL_TAG
            .iter()
            .all(|tag| tags.contains(tag))
        {
            return Err(format!(
                "Both M5 and LN must be matched when merging dictionaries. Found: {}",
                tags.join(",")
            ));
        }
        if !first
            .sequences
            .iter()
            .map(SAMSequenceRecord::getSequenceName)
            .eq(second
                .sequences
                .iter()
                .map(SAMSequenceRecord::getSequenceName))
        {
            let names = |d: &Self| {
                d.sequences
                    .iter()
                    .map(|r| r.getSequenceName().unwrap_or("null"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(format!("Do not use this function to merge dictionaries with different sequences in them. Sequences must be in the same order as well. Found [{}] and [{}].",names(first),names(second)));
        }
        let mut merged = Self::new();
        for (a, b) in first.sequences.iter().zip(&second.sequences) {
            let name = a.getSequenceName().unwrap_or("null");
            let mut record = SAMSequenceRecord::fromOptionalName(
                a.getSequenceName(),
                SAMSequenceRecord::UNKNOWN_SEQUENCE_LENGTH,
            )
            .map_err(|e| e.to_string())?;
            // Linked attributes are populated in the source HashSet's bucket
            // order. Use the same Java string hashes as the other map ports.
            let mut keys = ListMap::<&str, ()>::new();
            for (key, _) in a.getAttributes().iter().chain(b.getAttributes()) {
                keys.put(key.as_str(), Vec::new());
            }
            for &key in keys.keySet() {
                let first_value = a.getAttribute(key);
                let second_value = b.getAttribute(key);
                if let (Some(left), Some(right)) = (first_value, second_value) {
                    if left != right {
                        let message=format!("Found sequence entry for which tags differ: {name} and tag {key} has the two values: {left} and {right}.");
                        if tags.contains(&key) {
                            return Err(format!("Cannot merge dictionaries. {message}"));
                        }
                        warn(&format!("{message} Using {left}"));
                    }
                }
                record.setAttribute(key, first_value.or(second_value));
            }
            let (x, y) = (a.getSequenceLength(), b.getSequenceLength());
            if x != 0 && y != 0 && x != y {
                return Err(format!("Cannot merge the two dictionaries. Found sequence entry for which lengths differ: {name} has lengths {x} and {y}"));
            }
            // Java adds the blank record before it sets AN. Merged AN fields
            // therefore do not populate the alias table.
            let slot = merged.sequences.len();
            record.setSequenceLength(if x == 0 { y } else { x });
            record.setSequenceIndex(slot as i32);
            match record.getSequenceName() {
                Some(primary) => {
                    merged.names.insert(primary.to_owned(), slot);
                }
                None => merged.unnamed = Some(slot),
            }
            merged.sequences.push(record);
        }
        Ok(merged)
    }
}
