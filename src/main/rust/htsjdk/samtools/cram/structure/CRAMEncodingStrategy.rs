/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Slice sizing, metadata retention and per-series compression choices.
//! The optional pre-built header encoding map is passed through unchanged.
//! Its generic type M permits storage without constructing codecs here.
#![allow(non_snake_case)]

use super::super::common::{CRAMVersion, CramVersions};
use super::{CRAMCompressionProfile, CompressorDescriptor, DataSeries};
use std::{
    collections::BTreeMap,
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

pub type CompressorMap = BTreeMap<DataSeries, CompressorDescriptor>;
pub type TrialCandidatesMap = BTreeMap<DataSeries, Arc<[CompressorDescriptor]>>;

#[derive(Clone, Debug)]
pub struct CRAMEncodingStrategy<M = ()> {
    version: CRAMVersion,
    gzip: i32,
    minimum: i32,
    reads: i32,
    bases: i64,
    slices: i32,
    compressors: Option<CompressorMap>,
    candidates: Option<TrialCandidatesMap>,
    store_nm: bool,
    store_md: bool,
    custom: Option<M>,
}

impl CRAMEncodingStrategy {
    pub const DEFAULT_MINIMUM_SINGLE_REFERENCE_SLICE_THRESHOLD: i32 = 1000;
    pub const DEFAULT_READS_PER_SLICE: i32 = 10_000;
    pub const DEFAULT_BASES_PER_READ: i32 = 500;

    pub fn new() -> Self {
        Self::default()
    }
}
impl<M> Default for CRAMEncodingStrategy<M> {
    fn default() -> Self {
        CRAMCompressionProfile::NORMAL.strategy()
    }
}

impl<M> CRAMEncodingStrategy<M> {
    pub(super) fn unconfigured() -> Self {
        Self {
            version: CramVersions::CRAM_v3_1,
            gzip: 5,
            minimum: CRAMEncodingStrategy::DEFAULT_MINIMUM_SINGLE_REFERENCE_SLICE_THRESHOLD,
            reads: CRAMEncodingStrategy::DEFAULT_READS_PER_SLICE,
            bases: 0,
            slices: 1,
            compressors: None,
            candidates: None,
            store_nm: false,
            store_md: false,
            custom: None,
        }
    }

    pub const fn getCramVersion(&self) -> CRAMVersion {
        self.version
    }
    pub fn setCramVersion(
        &mut self,
        version: impl Into<Option<CRAMVersion>>,
    ) -> Result<&mut Self, String> {
        // ValidationUtils.nonNull appends its own suffix to the supplied text.
        self.version = version
            .into()
            .ok_or("CRAM version must not be null cannot be null.")?;
        Ok(self)
    }
    pub fn setReadsPerSlice(&mut self, reads: i32) -> Result<&mut Self, String> {
        if reads <= 0 || reads < self.minimum {
            return Err(format!(
                "Reads per slice must be > 0 and >= minimum single reference slice size ({})",
                self.minimum
            ));
        }
        self.reads = reads;
        Ok(self)
    }
    pub fn setMinimumSingleReferenceSliceSize(
        &mut self,
        minimum: i32,
    ) -> Result<&mut Self, String> {
        if minimum > self.reads {
            return Err(format!(
                "Minimum single reference slice size must be <= the reads per slice size ({})",
                self.reads
            ));
        }
        self.minimum = minimum;
        Ok(self)
    }
    pub const fn getMinimumSingleReferenceSliceSize(&self) -> i32 {
        self.minimum
    }
    pub fn setBasesPerSlice(&mut self, bases: i64) -> Result<&mut Self, String> {
        if bases < 0 {
            return Err("basesPerSlice must be >= 0".to_owned());
        }
        self.bases = bases;
        Ok(self)
    }
    pub fn getBasesPerSlice(&self) -> i64 {
        if self.bases > 0 {
            self.bases
        } else {
            i64::from(self.reads) * i64::from(CRAMEncodingStrategy::DEFAULT_BASES_PER_READ)
        }
    }
    pub fn setGZIPCompressionLevel(&mut self, level: i32) -> Result<&mut Self, String> {
        if !(0..=10).contains(&level) {
            return Err("cram gzip compression level must be >= 0 and <= 10".to_owned());
        }
        self.gzip = level;
        Ok(self)
    }
    pub fn setSlicesPerContainer(&mut self, slices: i32) -> Result<&mut Self, String> {
        if slices <= 0 {
            return Err("slicesPerContainer must be > 0".to_owned());
        }
        self.slices = slices;
        Ok(self)
    }
    pub fn setCompressorMap<'a>(
        &mut self,
        map: impl Into<Option<&'a CompressorMap>>,
    ) -> Result<&mut Self, String> {
        self.compressors = Some(
            map.into()
                .ok_or("compressor map must not be null cannot be null.")?
                .clone(),
        );
        Ok(self)
    }
    pub fn getCompressorMap(&self) -> Option<&CompressorMap> {
        self.compressors.as_ref()
    }
    pub fn getCompressorMapMut(&mut self) -> Option<&mut CompressorMap> {
        self.compressors.as_mut()
    }
    /// Clone the map while sharing immutable candidate sequences.
    pub fn setTrialCandidatesMap(&mut self, map: Option<&TrialCandidatesMap>) -> &mut Self {
        self.candidates = map.cloned();
        self
    }
    pub fn getTrialCandidatesMap(&self) -> Option<&TrialCandidatesMap> {
        self.candidates.as_ref()
    }
    pub fn getTrialCandidatesMapMut(&mut self) -> Option<&mut TrialCandidatesMap> {
        self.candidates.as_mut()
    }
    pub fn setCustomCompressionHeaderEncodingMap(&mut self, map: Option<M>) {
        self.custom = map;
    }
    pub fn getCustomCompressionHeaderEncodingMap(&self) -> Option<&M> {
        self.custom.as_ref()
    }
    pub fn getCustomCompressionHeaderEncodingMapMut(&mut self) -> Option<&mut M> {
        self.custom.as_mut()
    }
    pub fn setStoreNM(&mut self, store: bool) -> &mut Self {
        self.store_nm = store;
        self
    }
    pub const fn getStoreNM(&self) -> bool {
        self.store_nm
    }
    pub fn setStoreMD(&mut self, store: bool) -> &mut Self {
        self.store_md = store;
        self
    }
    pub const fn getStoreMD(&self) -> bool {
        self.store_md
    }
    pub const fn getGZIPCompressionLevel(&self) -> i32 {
        self.gzip
    }
    pub const fn getReadsPerSlice(&self) -> i32 {
        self.reads
    }
    pub const fn getSlicesPerContainer(&self) -> i32 {
        self.slices
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool
    where
        M: 'a,
    {
        other.into().is_some_and(|that| that == self)
    }
    pub fn hashCode(&self) -> i32 {
        let map_hash = self
            .compressors
            .iter()
            .flat_map(|m| m.iter())
            .fold(0i32, |sum, (key, value)| {
                sum.wrapping_add(key.hashCode() ^ value.hashCode())
            });
        [self.gzip, self.minimum, self.reads, self.slices, map_hash]
            .into_iter()
            .fold(self.version.hashCode(), |n, v| {
                n.wrapping_mul(31).wrapping_add(v)
            })
    }
}

// Upstream excludes the base limit, trial map, tag flags and custom map.
impl<M> PartialEq for CRAMEncodingStrategy<M> {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.gzip == other.gzip
            && self.minimum == other.minimum
            && self.reads == other.reads
            && self.slices == other.slices
            && self.compressors == other.compressors
    }
}
impl<M> Eq for CRAMEncodingStrategy<M> {}
impl<M> Hash for CRAMEncodingStrategy<M> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.version.hash(state);
        self.gzip.hash(state);
        self.minimum.hash(state);
        self.reads.hash(state);
        self.slices.hash(state);
        self.compressors.hash(state);
    }
}
impl<M> fmt::Display for CRAMEncodingStrategy<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "CRAMEncodingStrategy{{cramVersion={}, gzipCompressionLevel={}, readsPerSlice={}, slicesPerContainer={}}}",
            self.version, self.gzip, self.reads, self.slices
        )
    }
}
