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

//! In-memory SAM header with ordered records, ID lookups, and text cloning.
//!
//! Headers own their sequence dictionary. Bulk record setters retain duplicate
//! IDs in the list and leave the last entry visible by ID. The incremental
//! methods instead reject duplicate IDs.
#![allow(non_snake_case)]

use super::{
    abstract_sam_header_record::Attributes,
    util::{BufferedLineReader, Log},
    AbstractSAMHeaderRecord, SAMProgramRecord, SAMReadGroupRecord, SAMSequenceDictionary,
    SAMSequenceRecord, SAMTag, SAMTextHeaderCodec, SAMValidationError,
};
use crate::htsjdk::beta::plugin::HtsHeader;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::atomic::{AtomicBool, Ordering},
};

macro_rules! order {
    ($kind:ident, $($variant:ident),+) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd,Hash)]
        pub enum $kind { $($variant),+ }
        impl $kind {
            pub const fn values() -> &'static [Self] { &[$(Self::$variant),+] }
            pub const fn name(self)->&'static str {
                match self { $(Self::$variant=>stringify!($variant)),+ }
            }
            pub const fn ordinal(self)->i32 { self as i32 }
            pub fn valueOf(name:&str)->Result<Self,String> {
                match name {
                    $(stringify!($variant)=>Ok(Self::$variant),)+
                    _=>Err(format!("No enum constant htsjdk.samtools.SAMFileHeader.{}.{name}",stringify!($kind)))
                }
            }
        }
        impl fmt::Display for $kind {
            fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {f.write_str(self.name())}
        }
    }
}
order!(SortOrder, unsorted, queryname, coordinate, duplicate, unknown);
order!(GroupOrder, none, query, reference);

impl SortOrder {
    /// Return the Java comparator class name. The legacy getter calls
    /// getClass on a null comparator for unsorted and unknown headers.
    #[deprecated(note = "Use SortOrder::getComparatorInstance")]
    pub fn getComparator(self) -> Result<&'static str, super::SAMRecordError> {
        self.comparatorClassName().ok_or_else(|| {
            super::SAMRecordError::NullPointer(
                "Cannot invoke \"Object.getClass()\" because the return value of \"java.util.function.Supplier.get()\" is null".into(),
            )
        })
    }

    /// Comparator metadata for dispatch by downstream SAMRecord implementations.
    /// No SAMRecord comparison is performed by this header type.
    pub const fn comparatorClassName(self) -> Option<&'static str> {
        match self {
            Self::unsorted | Self::unknown => None,
            Self::queryname => Some("htsjdk.samtools.SAMRecordQueryNameComparator"),
            Self::coordinate => Some("htsjdk.samtools.SAMRecordCoordinateComparator"),
            Self::duplicate => Some("htsjdk.samtools.SAMRecordDuplicateComparator"),
        }
    }
}

#[derive(Clone, Default, Debug)]
struct IdLookup {
    positions: HashMap<String, usize>,
    missing: Option<usize>,
}
impl IdLookup {
    fn put(&mut self, id: Option<&str>, index: usize) {
        match id {
            Some(name) => {
                self.positions.insert(name.to_owned(), index);
            }
            None => self.missing = Some(index),
        }
    }
    fn get(&self, id: Option<&str>) -> Option<usize> {
        match id {
            // This map starts empty and only grows. A single registered ID
            // lives in the first small allocation. Compare the stored key,
            // not the possibly replaced record, to preserve lookup semantics.
            Some(name) if self.positions.len() == 1 => self
                .positions
                .iter()
                .next()
                .and_then(|(key, &i)| (key == name).then_some(i)),
            Some(name) => self.positions.get(name).copied(),
            None => self.missing,
        }
    }
}

#[derive(Debug)]
pub struct SAMFileHeader {
    /// `getGroupOrder` has warned about the present tag of this header.
    group_order_told: AtomicBool,
    attributes: Attributes,
    dictionary: SAMSequenceDictionary,
    groups: Vec<SAMReadGroupRecord>,
    programs: Vec<SAMProgramRecord>,
    group_ids: IdLookup,
    program_ids: IdLookup,
    comments: Vec<String>,
    errors: Vec<SAMValidationError>,
}

impl Default for SAMFileHeader {
    fn default() -> Self {
        Self::new()
    }
}
impl HtsHeader for SAMFileHeader {}
impl PartialEq for SAMFileHeader {
    fn eq(&self, other: &Self) -> bool {
        self.attributes == other.attributes
            && self.programs == other.programs
            && self.groups == other.groups
            && self.dictionary == other.dictionary
    }
}
impl Eq for SAMFileHeader {}
impl fmt::Display for SAMFileHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SAMFileHeader{}", self.attributes)
    }
}
impl AbstractSAMHeaderRecord for SAMFileHeader {
    fn getAttributes(&self) -> &[(String, String)] {
        self.attributes.entries()
    }
    fn setAttribute(&mut self, key: &str, value: Option<&str>) {
        // The shared trait is infallible. Use the inherent setter to observe
        // a rejected null SO value. Either path leaves that tag unchanged.
        let _ = Self::setAttribute(self, key, value);
    }
    fn getStandardTags(&self) -> &'static [&'static str] {
        Self::STANDARD_TAGS
    }
    fn getSAMString(&self) -> String {
        Self::getSAMString(self)
    }
}
impl SAMFileHeader {
    pub const VERSION_TAG: &'static str = "VN";
    pub const SORT_ORDER_TAG: &'static str = "SO";
    pub const GROUP_ORDER_TAG: &'static str = "GO";
    pub const CURRENT_VERSION: &'static str = "1.6";
    pub const ACCEPTABLE_VERSIONS: &'static [&'static str] =
        &["1.0", "1.3", "1.4", "1.5", Self::CURRENT_VERSION];
    pub const STANDARD_TAGS: &'static [&'static str] = &["VN", "SO", "GO"];

    pub fn new() -> Self {
        Self::withSequenceDictionary(SAMSequenceDictionary::new())
    }
    pub fn withSequenceDictionary(dictionary: SAMSequenceDictionary) -> Self {
        let mut attributes = Attributes::default();
        attributes.set(Self::VERSION_TAG, Some(Self::CURRENT_VERSION));
        Self {
            group_order_told: AtomicBool::new(false),
            attributes,
            dictionary,
            groups: Vec::new(),
            programs: Vec::new(),
            group_ids: IdLookup::default(),
            program_ids: IdLookup::default(),
            comments: Vec::new(),
            errors: Vec::new(),
        }
    }
    pub fn getVersion(&self) -> Option<&str> {
        self.getAttribute(Self::VERSION_TAG)
    }
    pub fn getCreator(&self) -> Option<&str> {
        self.getAttribute("CR")
    }
    pub fn getStandardTags(&self) -> &'static [&'static str] {
        Self::STANDARD_TAGS
    }
    pub fn getAttribute(&self, key: &str) -> Option<&str> {
        self.attributes.get(key)
    }
    pub fn getAttributes(&self) -> &[(String, String)] {
        self.attributes.entries()
    }
    pub fn getAttributesMut(&mut self) -> impl Iterator<Item = (&str, &mut String)> {
        self.attributes.entries_mut()
    }
    pub fn setAttribute(&mut self, key: &str, value: Option<&str>) -> Result<(), &'static str> {
        if key == Self::SORT_ORDER_TAG {
            let value = value.ok_or("Name is null")?;
            self.setSortOrder(SortOrder::valueOf(value).unwrap_or(SortOrder::unknown));
        } else {
            if key == Self::GROUP_ORDER_TAG {
                *self.group_order_told.get_mut() = false;
            }
            self.attributes.set(key, value);
        }
        Ok(())
    }
    pub fn setObjectAttribute(
        &mut self,
        key: &str,
        value: Option<&dyn fmt::Display>,
    ) -> Result<(), &'static str> {
        if value.is_none() && matches!(key, Self::SORT_ORDER_TAG | Self::GROUP_ORDER_TAG) {
            return Err("Cannot invoke \"Object.toString()\" because \"value\" is null");
        }
        self.setAttribute(key, value.map(ToString::to_string).as_deref())
    }
    pub fn setTagAttribute(
        &mut self,
        tag: SAMTag,
        value: Option<&str>,
    ) -> Result<(), &'static str> {
        self.setAttribute(tag.name(), value)
    }

    pub fn getSequenceDictionary(&self) -> &SAMSequenceDictionary {
        &self.dictionary
    }
    pub fn getSequenceDictionaryMut(&mut self) -> &mut SAMSequenceDictionary {
        &mut self.dictionary
    }
    pub fn setSequenceDictionary(&mut self, dictionary: SAMSequenceDictionary) {
        self.dictionary = dictionary;
    }
    pub fn addSequence(&mut self, record: SAMSequenceRecord) -> Result<(), String> {
        self.dictionary.addSequence(record)
    }
    pub fn getSequence<'a>(&self, name: impl Into<Option<&'a str>>) -> Option<&SAMSequenceRecord> {
        self.dictionary.getSequence(name)
    }
    pub fn getSequenceByIndex(&self, index: i32) -> Option<&SAMSequenceRecord> {
        self.dictionary.getSequenceByIndex(index)
    }
    pub fn getSequenceIndex<'a>(&self, name: impl Into<Option<&'a str>>) -> i32 {
        self.dictionary.getSequenceIndex(name)
    }

    pub fn getReadGroups(&self) -> &[SAMReadGroupRecord] {
        &self.groups
    }
    pub fn getReadGroup<'a>(&self, id: impl Into<Option<&'a str>>) -> Option<&SAMReadGroupRecord> {
        self.groups.get(self.groupIndex(id.into())?)
    }
    pub(super) fn groupIndex(&self, id: Option<&str>) -> Option<usize> {
        self.group_ids.get(id)
    }
    pub fn getReadGroupMut<'a>(
        &mut self,
        id: impl Into<Option<&'a str>>,
    ) -> Option<&mut SAMReadGroupRecord> {
        self.groups.get_mut(self.group_ids.get(id.into())?)
    }
    pub fn setReadGroups(&mut self, groups: impl IntoIterator<Item = SAMReadGroupRecord>) {
        self.groups = groups.into_iter().collect();
        self.group_ids = IdLookup::default();
        for (i, g) in self.groups.iter().enumerate() {
            self.group_ids.put(g.getId(), i);
        }
    }
    pub fn addReadGroup(&mut self, group: SAMReadGroupRecord) -> Result<(), String> {
        let id = group.getId();
        if self.group_ids.get(id).is_some() {
            return Err(format!(
                "Read group with group id {} already exists in SAMFileHeader!",
                id.unwrap_or("null")
            ));
        }
        self.group_ids.put(id, self.groups.len());
        self.groups.push(group);
        Ok(())
    }

    pub fn getProgramRecords(&self) -> &[SAMProgramRecord] {
        &self.programs
    }
    pub fn getProgramRecord<'a>(
        &self,
        id: impl Into<Option<&'a str>>,
    ) -> Option<&SAMProgramRecord> {
        self.programs.get(self.program_ids.get(id.into())?)
    }
    pub fn getProgramRecordMut<'a>(
        &mut self,
        id: impl Into<Option<&'a str>>,
    ) -> Option<&mut SAMProgramRecord> {
        self.programs.get_mut(self.program_ids.get(id.into())?)
    }
    pub fn setProgramRecords(&mut self, programs: impl IntoIterator<Item = SAMProgramRecord>) {
        self.programs = programs.into_iter().collect();
        self.program_ids = IdLookup::default();
        for (i, p) in self.programs.iter().enumerate() {
            self.program_ids.put(p.getId(), i);
        }
    }
    pub fn addProgramRecord(&mut self, record: SAMProgramRecord) -> Result<(), String> {
        let id = record.getId();
        if self.program_ids.get(id).is_some() {
            return Err(format!(
                "Program record with group id {} already exists in SAMFileHeader!",
                id.unwrap_or("null")
            ));
        }
        self.program_ids.put(id, self.programs.len());
        self.programs.push(record);
        Ok(())
    }
    pub fn createProgramRecord(&mut self) -> Result<&mut SAMProgramRecord, String> {
        for i in 0..i32::MAX {
            let id = i.to_string();
            if !self.program_ids.positions.contains_key(&id) {
                let index = self.programs.len();
                self.addProgramRecord(SAMProgramRecord::new(id))?;
                return Ok(&mut self.programs[index]);
            }
        }
        Err("Surprising number of SAMProgramRecords".to_owned())
    }

    pub fn getSortOrder(&self) -> SortOrder {
        self.getAttribute(Self::SORT_ORDER_TAG)
            .map_or(SortOrder::unsorted, |s| {
                SortOrder::valueOf(s).unwrap_or(SortOrder::unknown)
            })
    }
    pub fn setSortOrder(&mut self, order: SortOrder) {
        self.attributes
            .set(Self::SORT_ORDER_TAG, Some(order.name()));
    }
    pub fn getGroupOrder(&self) -> GroupOrder {
        let Some(name) = self.getAttribute(Self::GROUP_ORDER_TAG) else {
            return GroupOrder::none;
        };
        GroupOrder::valueOf(name).unwrap_or_else(|_| {
            if !self.group_order_told.swap(true, Ordering::Relaxed) {
                Log::getInstance("SAMFileHeader").warn([
                    "Found non conforming header GO tag: ",
                    name,
                    ". Treating as 'none'.",
                ]);
            }
            GroupOrder::none
        })
    }
    pub fn setGroupOrder(&mut self, order: GroupOrder) {
        self.attributes
            .set(Self::GROUP_ORDER_TAG, Some(order.name()));
    }
    #[deprecated(note = "Header text is no longer stored")]
    pub fn getTextHeader(&self) -> Option<&str> {
        None
    }
    #[deprecated(note = "Header text is no longer stored")]
    pub fn setTextHeader(&mut self, _text: Option<&str>) {}

    pub fn getComments(&self) -> &[String] {
        &self.comments
    }
    pub fn addComment(&mut self, comment: &str) {
        let prefix = SAMTextHeaderCodec::COMMENT_PREFIX;
        self.comments.push(if comment.starts_with(prefix) {
            comment.to_owned()
        } else {
            format!("{prefix}{comment}")
        });
    }
    pub fn setComments<S: AsRef<str>>(&mut self, comments: impl IntoIterator<Item = S>) {
        self.comments.clear();
        for comment in comments {
            self.addComment(comment.as_ref());
        }
    }
    pub fn getValidationErrors(&self) -> &[SAMValidationError] {
        &self.errors
    }
    pub fn addValidationError(&mut self, error: SAMValidationError) {
        self.errors.push(error);
    }
    pub fn setValidationErrors(&mut self, errors: impl IntoIterator<Item = SAMValidationError>) {
        self.errors = errors.into_iter().collect();
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> Result<i32, &'static str> {
        let mut groups = 1i32;
        for group in &self.groups {
            groups = groups.wrapping_mul(31).wrapping_add(group.hashCode()?);
        }
        let programs = self
            .programs
            .iter()
            .fold(1i32, |v, p| v.wrapping_mul(31).wrapping_add(p.hashCode()));
        Ok([self.dictionary.hashCode(), groups, programs]
            .into_iter()
            .fold(self.attributesHashCode(), |v, x| {
                v.wrapping_mul(31).wrapping_add(x)
            }))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
    pub fn getSAMString(&self) -> String {
        SAMTextHeaderCodec::render(self, false)
    }

    /// An exact copy, unlike the result of Java's clone. It serves where Java changes or passes on
    /// the header itself.
    pub fn duplicate(&self) -> Self {
        Self {
            group_order_told: AtomicBool::new(false),
            attributes: self.attributes.clone(),
            dictionary: self.dictionary.clone(),
            groups: self.groups.clone(),
            programs: self.programs.clone(),
            group_ids: self.group_ids.clone(),
            program_ids: self.program_ids.clone(),
            comments: self.comments.clone(),
            errors: self.errors.clone(),
        }
    }
    /// Cloning in HTSJDK serializes and decodes with silent validation.
    /// It can fail for duplicate IDs and other malformed in-memory records.
    pub fn tryClone(&self) -> Result<Self, super::SAMHeaderError> {
        let text = self.getSAMString();
        SAMTextHeaderCodec::new().decode(
            &mut BufferedLineReader::fromString(&text),
            Some("SAMFileHeader.clone"),
        )
    }
}

/// Issues distinct program IDs independently of subsequent header edits.
#[derive(Debug, Clone)]
pub struct PgIdGenerator {
    ids: HashSet<String>,
    null_taken: bool,
    counter: i32,
}
impl PgIdGenerator {
    pub fn new(header: &SAMFileHeader) -> Self {
        let mut ids = HashSet::new();
        let mut null_taken = false;
        for p in header.getProgramRecords() {
            if let Some(id) = p.getId() {
                ids.insert(id.to_owned());
            } else {
                null_taken = true;
            }
        }
        let counter = (ids.len() as i32).wrapping_add(i32::from(null_taken));
        Self {
            ids,
            null_taken,
            counter,
        }
    }
    fn suffix(mut n: i32) -> String {
        if n == 0 {
            return "0".to_owned();
        }
        let mut out = Vec::new();
        while n > 0 {
            out.push(b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[(n % 36) as usize] as char);
            n /= 36;
        }
        out.into_iter().rev().collect()
    }
    pub fn getNonCollidingId(&mut self, id: &str) -> String {
        if self.ids.insert(id.to_owned()) {
            self.counter = self.counter.wrapping_add(1);
            return id.to_owned();
        }
        self.nextId(id)
    }
    fn nextId(&mut self, id: &str) -> String {
        loop {
            let candidate = format!("{id}.{}", Self::suffix(self.counter));
            self.counter = self.counter.wrapping_add(1);
            if self.ids.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
    pub fn getNonCollidingOptionalId(&mut self, id: Option<&str>) -> Option<String> {
        match id {
            Some(id) => Some(self.getNonCollidingId(id)),
            None if self.null_taken => Some(self.nextId("null")),
            None => {
                self.null_taken = true;
                self.counter = self.counter.wrapping_add(1);
                None
            }
        }
    }
}

#[cfg(test)]
mod comparator_tests {
    use super::SortOrder;

    #[test]
    #[allow(deprecated)]
    fn legacy_comparator_class_matches_java() {
        for (order, class) in [
            (
                SortOrder::queryname,
                "htsjdk.samtools.SAMRecordQueryNameComparator",
            ),
            (
                SortOrder::coordinate,
                "htsjdk.samtools.SAMRecordCoordinateComparator",
            ),
            (
                SortOrder::duplicate,
                "htsjdk.samtools.SAMRecordDuplicateComparator",
            ),
        ] {
            assert_eq!(order.getComparator().unwrap(), class);
        }
        for order in [SortOrder::unsorted, SortOrder::unknown] {
            assert_eq!(
                order.getComparator().unwrap_err().className(),
                "java.lang.NullPointerException"
            );
            assert!(order.getComparatorInstance().is_none());
        }
    }
}
