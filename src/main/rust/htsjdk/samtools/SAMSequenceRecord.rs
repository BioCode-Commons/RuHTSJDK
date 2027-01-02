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

//! A SAM @SQ header line with one-based inclusive coordinates.
#![allow(non_snake_case)]

use super::{
    abstract_sam_header_record::{header_record, Attributes},
    util::{JavaComparable, Locatable, StringUtil, TupleElement},
    SAMException,
};
use std::{
    collections::HashSet,
    fmt,
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, OnceLock,
    },
};

const LEGAL_RNAME_PATTERN: &str = "[0-9A-Za-z!#$%&+./:;?@^_|~-][0-9A-Za-z!#$%&*+./:;=?@^_|~-]*";

fn legal_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().enumerate().all(|(i, ch)| {
            ch.is_ascii_alphanumeric()
                || b"!#$%&+./:;?@^_|~-".contains(&ch)
                || (i > 0 && matches!(ch, b'*' | b'='))
        })
}

// BigInteger(hex,16) compares the numeric value. Keep the significant
// digits instead of limiting length to the usual 128-bit MD5 width.
fn hexadecimal(text: &str) -> Result<(bool, Vec<u8>), String> {
    let s = text.strip_prefix(['+', '-']).unwrap_or(text);
    if s.is_empty() {
        return Err("Zero length BigInteger".to_owned());
    }
    if s.contains(['+', '-']) {
        return Err("Illegal embedded sign character".to_owned());
    }
    let mut digits = Vec::new();
    for c in s.chars() {
        let digit = StringUtil::fromHexDigit(c)
            .map_err(|_| format!("For input string: \"{s}\" under radix 16"))?;
        if digit != 0 || !digits.is_empty() {
            digits.push(digit);
        }
    }
    Ok((text.starts_with('-') && !digits.is_empty(), digits))
}

#[derive(Debug)]
pub struct SAMSequenceRecord {
    name: Option<Arc<str>>,
    length: i32,
    index: i32,
    attributes: Attributes,
    // Only records in a dictionary returned by an interval decoder publish length changes.
    published_length: Option<Arc<AtomicI32>>,
    // Only interval filters that still have this reference ahead need an index.
    published_index: OnceLock<Arc<AtomicI32>>,
}

// A cloned record owns its values. Only changes to the actual header are visible
// to its decoder. The optional publication channel is not part of record identity.
impl Clone for SAMSequenceRecord {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            length: self.length,
            index: self.index,
            attributes: self.attributes.clone(),
            published_length: None,
            published_index: OnceLock::new(),
        }
    }
}
impl PartialEq for SAMSequenceRecord {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.length == other.length
            && self.index == other.index
            && self.attributes == other.attributes
    }
}
impl Eq for SAMSequenceRecord {}
header_record!(SAMSequenceRecord);
impl SAMSequenceRecord {
    pub const UNAVAILABLE_SEQUENCE_INDEX: i32 = -1;
    pub const UNKNOWN_SEQUENCE_LENGTH: i32 = 0;
    pub const SEQUENCE_NAME_TAG: &'static str = "SN";
    pub const ALTERNATIVE_SEQUENCE_NAME_TAG: &'static str = "AN";
    pub const SEQUENCE_LENGTH_TAG: &'static str = "LN";
    pub const MD5_TAG: &'static str = "M5";
    pub const ASSEMBLY_TAG: &'static str = "AS";
    pub const URI_TAG: &'static str = "UR";
    pub const SPECIES_TAG: &'static str = "SP";
    pub const DESCRIPTION_TAG: &'static str = "DS";
    pub const RESERVED_RNEXT_SEQUENCE_NAME: &'static str = "=";
    #[deprecated(note = "Use RESERVED_RNEXT_SEQUENCE_NAME")]
    pub const RESERVED_MRNM_SEQUENCE_NAME: &'static str = Self::RESERVED_RNEXT_SEQUENCE_NAME;
    pub const STANDARD_TAGS: &'static [&'static str] = &["SN", "LN", "AS", "AN", "M5", "UR", "SP"];

    pub fn new(name: &str, length: i32) -> Result<Self, SAMException> {
        Self::fromOptionalName(Some(name), length)
    }
    pub(crate) fn fromOptionalName(name: Option<&str>, length: i32) -> Result<Self, SAMException> {
        if let Some(s) = name {
            Self::validateSequenceName(s)?;
        }
        Ok(Self {
            name: name.map(Arc::from),
            length,
            index: Self::UNAVAILABLE_SEQUENCE_INDEX,
            attributes: Attributes::default(),
            published_length: None,
            published_index: OnceLock::new(),
        })
    }
    pub fn withUnknownLength(name: &str) -> Result<Self, SAMException> {
        Self::new(name, Self::UNKNOWN_SEQUENCE_LENGTH)
    }
    pub fn getSequenceName(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub(crate) fn sharedSequenceName(&self) -> Option<&Arc<str>> {
        self.name.as_ref()
    }
    pub fn getSequenceLength(&self) -> i32 {
        self.length
    }
    pub fn setSequenceLength(&mut self, value: i32) -> &mut Self {
        self.length = value;
        if let Some(shared) = &self.published_length {
            shared.store(value, Ordering::Relaxed);
        }
        self
    }
    pub(super) fn publish_length(&mut self) -> Arc<AtomicI32> {
        self.published_length
            .get_or_insert_with(|| Arc::new(AtomicI32::new(self.length)))
            .clone()
    }
    pub fn getSequenceIndex(&self) -> i32 {
        self.index
    }
    pub(super) fn publish_index(&self) -> Arc<AtomicI32> {
        self.published_index
            .get_or_init(|| Arc::new(AtomicI32::new(self.index)))
            .clone()
    }
    pub fn setSequenceIndex(&mut self, value: i32) -> &mut Self {
        self.index = value;
        if let Some(index) = self.published_index.get() {
            index.store(value, Ordering::Relaxed);
        }
        self
    }
    pub fn getAssembly(&self) -> Option<&str> {
        self.getAttribute(Self::ASSEMBLY_TAG)
    }
    pub fn setAssembly(&mut self, value: Option<&str>) -> &mut Self {
        self.setAttribute(Self::ASSEMBLY_TAG, value);
        self
    }
    pub fn getSpecies(&self) -> Option<&str> {
        self.getAttribute(Self::SPECIES_TAG)
    }
    pub fn setSpecies(&mut self, value: Option<&str>) -> &mut Self {
        self.setAttribute(Self::SPECIES_TAG, value);
        self
    }
    pub fn getMd5(&self) -> Option<&str> {
        self.getAttribute(Self::MD5_TAG)
    }
    pub fn setMd5(&mut self, value: Option<&str>) -> &mut Self {
        self.setAttribute(Self::MD5_TAG, value);
        self
    }
    pub fn getDescription(&self) -> Option<&str> {
        self.getAttribute(Self::DESCRIPTION_TAG)
    }
    pub fn setDescription(&mut self, value: Option<&str>) -> &mut Self {
        self.setAttribute(Self::DESCRIPTION_TAG, value);
        self
    }

    /// Retain input order for a raw AN tag, discarding duplicate names and
    /// the trailing empty fields that Java String.split removes.
    pub fn getAlternativeSequenceNames(&self) -> Vec<&str> {
        let Some(raw) = self.getAttribute(Self::ALTERNATIVE_SEQUENCE_NAME_TAG) else {
            return Vec::new();
        };
        if raw.is_empty() {
            return vec![""];
        }
        let trimmed = raw.trim_end_matches(',');
        if trimmed.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        trimmed.split(',').filter(|s| seen.insert(*s)).collect()
    }
    pub fn addAlternativeSequenceName(&mut self, name: &str) -> Result<(), String> {
        let Some(primary) = self.getSequenceName() else {
            return Err(
                "Cannot invoke \"String.equals(Object)\" because \"this.mSequenceName\" is null"
                    .to_owned(),
            );
        };
        let mut names = self.getAlternativeSequenceNames();
        if primary != name {
            names.push(name);
        }
        let encoded = Self::encode_names(names)?;
        self.setAttribute(Self::ALTERNATIVE_SEQUENCE_NAME_TAG, encoded.as_deref());
        Ok(())
    }
    pub fn setAlternativeSequenceName(
        &mut self,
        names: Option<&[&str]>,
    ) -> Result<&mut Self, String> {
        let encoded = Self::encode_names(names.unwrap_or_default().to_vec())?;
        self.setAttribute(Self::ALTERNATIVE_SEQUENCE_NAME_TAG, encoded.as_deref());
        Ok(self)
    }
    fn encode_names(mut names: Vec<&str>) -> Result<Option<String>, String> {
        if names.is_empty() {
            return Ok(None);
        }
        names.sort_unstable_by(|a, b| a.javaCompareTo(b).cmp(&0));
        names.dedup();
        for name in &names {
            if !legal_name(name) {
                return Err(format!("Invalid alternative sequence name '{name}': do not match the pattern {LEGAL_RNAME_PATTERN}"));
            }
        }
        Ok(Some(names.join(",")))
    }
    pub fn hasAlternativeSequenceNames(&self) -> bool {
        self.getAttribute(Self::ALTERNATIVE_SEQUENCE_NAME_TAG)
            .is_some()
    }

    /// Match dictionary position and known lengths before examining MD5 or
    /// aliases. A pair of MD5 values takes precedence over both names.
    pub fn isSameSequence(&self, other: Option<&Self>) -> Result<bool, String> {
        let Some(other) = other else { return Ok(false) };
        if std::ptr::eq(self, other) {
            return Ok(true);
        }
        if self.index != other.index
            || (self.length != Self::UNKNOWN_SEQUENCE_LENGTH
                && other.length != Self::UNKNOWN_SEQUENCE_LENGTH
                && self.length != other.length)
        {
            return Ok(false);
        }
        if let (Some(a), Some(b)) = (self.getMd5(), other.getMd5()) {
            return Ok(hexadecimal(a)? == hexadecimal(b)?);
        }
        Ok(self.name == other.name
            || other
                .getSequenceName()
                .is_some_and(|s| self.getAlternativeSequenceNames().contains(&s))
            || self
                .getSequenceName()
                .is_some_and(|s| other.getAlternativeSequenceNames().contains(&s)))
    }
    pub fn hashCode(&self) -> i32 {
        self.name.as_deref().map_or(0, TupleElement::javaHashCode)
    }
    pub fn truncateSequenceName(name: &str) -> &str {
        name.split([' ', '\t', '\n', '\x0b', '\x0c', '\r'])
            .next()
            .unwrap_or_default()
    }
    pub fn validateSequenceName(name: &str) -> Result<(), SAMException> {
        if legal_name(name) {
            Ok(())
        } else {
            Err(SAMException::withMessage(format!(
                "Sequence name '{name}' doesn't match regex: '{LEGAL_RNAME_PATTERN}' "
            )))
        }
    }
    pub fn getSAMString(&self) -> String {
        self.attributes.line(format!(
            "@SQ\tSN:{}\tLN:{}",
            self.getSequenceName().unwrap_or("null"),
            self.length
        ))
    }
    pub fn getContig(&self) -> Option<&str> {
        self.getSequenceName()
    }
    pub fn getStart(&self) -> i32 {
        1
    }
    pub fn getEnd(&self) -> i32 {
        self.length
    }
}
impl Locatable for SAMSequenceRecord {
    fn getContig(&self) -> Option<&str> {
        Self::getContig(self)
    }
    fn getStart(&self) -> i32 {
        Self::getStart(self)
    }
    fn getEnd(&self) -> i32 {
        Self::getEnd(self)
    }
}
impl fmt::Display for SAMSequenceRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "SAMSequenceRecord(name={},length={},dict_index={},assembly={},alternate_names=[{}])",
            self.getSequenceName().unwrap_or("null"),
            self.length,
            self.index,
            self.getAssembly().unwrap_or("null"),
            self.getAlternativeSequenceNames().join(", ")
        )
    }
}
