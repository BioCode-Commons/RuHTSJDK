//! GFF3 record data. Attribute iteration preserves input order, while equality
//! follows Java Map equality and ignores key order. The optional mutable alias
//! view leaves the original attributes and the hash unchanged.
#![allow(non_snake_case)]

use super::Gff3Constants as Keys;
use crate::htsjdk::{
    samtools::util::{Locatable, TupleElement},
    tribble::{annotation::Strand, TribbleException},
};
use std::{
    hash::{Hash, Hasher},
    sync::OnceLock,
};

#[derive(Clone, Debug)]
pub struct Gff3BaseData {
    contig: String,
    source: String,
    feature_type: String,
    start: i32,
    end: i32,
    score: f64,
    strand: Strand,
    phase: i32,
    attributes: Vec<(String, Vec<String>)>,
    alias_override: Option<Vec<String>>,
    /// Computed when it is asked for. Java does so in the constructor.
    hash: OnceLock<i32>,
}

fn score_bits(value: f64) -> u64 {
    if value.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        value.to_bits()
    }
}

fn list_hash(values: &[String]) -> i32 {
    values.iter().fold(1_i32, |h, x| {
        h.wrapping_mul(31).wrapping_add(x.javaHashCode())
    })
}

impl Gff3BaseData {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        contig: impl Into<String>,
        source: impl Into<String>,
        feature_type: impl Into<String>,
        start: i32,
        end: i32,
        score: f64,
        strand: Strand,
        phase: i32,
        attributes: impl IntoIterator<Item = (String, Vec<String>)>,
    ) -> Result<Self, TribbleException> {
        let mut data = Self {
            contig: contig.into(),
            source: source.into(),
            feature_type: feature_type.into(),
            start,
            end,
            score,
            strand,
            phase,
            attributes: Vec::new(),
            alias_override: None,
            hash: OnceLock::new(),
        };
        for (key, values) in attributes {
            if let Some((_, existing)) = data.attributes.iter_mut().find(|(k, _)| k == &key) {
                *existing = values;
            } else {
                data.attributes.push((key, values));
            }
        }
        Self::single(data.getAttribute(Keys::ID_ATTRIBUTE_KEY))?;
        Self::single(data.getAttribute(Keys::NAME_ATTRIBUTE_KEY))?;
        Ok(data)
    }
    pub(super) fn single(values: &[String]) -> Result<Option<&str>, TribbleException> {
        match values {
            [] => Ok(None),
            [s] => Ok(Some(s)),
            _ => Err(TribbleException::new(
                "Attribute has multiple values when only one expected",
            )),
        }
    }
    pub fn getSource(&self) -> &str {
        &self.source
    }
    pub fn getType(&self) -> &str {
        &self.feature_type
    }
    pub fn getScore(&self) -> f64 {
        self.score
    }
    pub fn getStrand(&self) -> Strand {
        self.strand
    }
    pub fn getPhase(&self) -> i32 {
        self.phase
    }
    pub fn getAttributes(&self) -> &[(String, Vec<String>)] {
        &self.attributes
    }
    pub fn getAttribute(&self, key: &str) -> &[String] {
        self.attributes
            .iter()
            .find(|(k, _)| k == key)
            .map_or(&[], |(_, v)| v.as_slice())
    }
    pub fn hasAttribute(&self, key: &str) -> bool {
        self.attributes.iter().any(|(k, _)| k == key)
    }
    pub fn getUniqueAttribute(&self, key: &str) -> Result<Option<&str>, String> {
        match self.getAttribute(key) {
            []=>Ok(None),
            [s]=>Ok(Some(s)),
            values=>Err(format!("getUniqueAttribute cannot be called with key={key} because it contains more than one value {}",values.join(", "))),
        }
    }
    pub fn getId(&self) -> Option<&str> {
        self.getAttribute(Keys::ID_ATTRIBUTE_KEY)
            .first()
            .map(String::as_str)
    }
    pub fn getName(&self) -> Option<&str> {
        self.getAttribute(Keys::NAME_ATTRIBUTE_KEY)
            .first()
            .map(String::as_str)
    }
    pub fn getAliases(&self) -> &[String] {
        self.alias_override
            .as_deref()
            .unwrap_or_else(|| self.getAttribute(Keys::ALIAS_ATTRIBUTE_KEY))
    }
    /// Model mutation through Java's getAliases() when the supplied Alias
    /// list is mutable. No Alias key yields None. The attribute snapshot and
    /// hash stay fixed, and equality also considers the live alias values.
    ///
    /// Rust takes ownership of the constructor data. An external list and
    /// other records do not share this mutable view.
    pub fn getAliasesMut(&mut self) -> Option<&mut Vec<String>> {
        if self.alias_override.is_none() {
            let (_, aliases) = self
                .attributes
                .iter()
                .find(|(key, _)| key == Keys::ALIAS_ATTRIBUTE_KEY)?;
            self.alias_override = Some(aliases.clone());
        }
        self.alias_override.as_mut()
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    /// JVM enum object hashes vary across processes. Native collections use
    /// the strand ordinal to give equal records a stable hash.
    pub fn hashCode(&self) -> i32 {
        *self
            .hash
            .get_or_init(|| self.hashCodeWithStrandHash(self.strand.ordinal()))
    }
    /// Supply the enum identity hash to reproduce a specific JVM's hash.
    pub fn hashCodeWithStrandHash(&self, strand_hash: i32) -> i32 {
        let attr_hash = self.attributes.iter().fold(0_i32, |sum, (key, values)| {
            sum.wrapping_add(key.javaHashCode() ^ list_hash(values))
        });
        let mut h = self.contig.javaHashCode();
        for v in [
            self.source.javaHashCode(),
            self.feature_type.javaHashCode(),
            self.start,
            self.end,
            (score_bits(self.score) as i64).javaHashCode(),
            self.phase,
            strand_hash,
            attr_hash,
        ] {
            h = h.wrapping_mul(31).wrapping_add(v);
        }
        for v in [self.getId(), self.getName()].into_iter().flatten() {
            h = h.wrapping_mul(31).wrapping_add(v.javaHashCode());
        }
        h.wrapping_mul(31)
            .wrapping_add(list_hash(self.getAttribute(Keys::ALIAS_ATTRIBUTE_KEY)))
    }
}
impl Locatable for Gff3BaseData {
    fn getContig(&self) -> Option<&str> {
        Some(&self.contig)
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl PartialEq for Gff3BaseData {
    fn eq(&self, other: &Self) -> bool {
        self.hashCode() == other.hashCode()
            && self.contig == other.contig
            && self.source == other.source
            && self.feature_type == other.feature_type
            && self.start == other.start
            && self.end == other.end
            && score_bits(self.score) == score_bits(other.score)
            && self.strand == other.strand
            && self.phase == other.phase
            && ((self.alias_override.is_none() && other.alias_override.is_none())
                || self.getAliases() == other.getAliases())
            && self.attributes.len() == other.attributes.len()
            && self
                .attributes
                .iter()
                .all(|(k, v)| other.hasAttribute(k) && other.getAttribute(k) == v.as_slice())
    }
}
impl Eq for Gff3BaseData {}
impl Hash for Gff3BaseData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hashCode().hash(state);
    }
}
