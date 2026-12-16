/*
 * Copyright (c) 2012 The Broad Institute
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

//! Reusable VariantContext construction with independent validation switches
//! for alleles, genotypes, and filters. Emitted records own their attributes
//! and share immutable genotype collections without forcing lazy decoding.
#![allow(non_snake_case)]
use super::{
    Allele, Genotype, GenotypesContext, VariantAttribute, VariantAttributes, VariantContext,
    VariantContextError as Error, VariantContextUtils, VariantValidation as Check,
};
use crate::htsjdk::{
    samtools::util::{JavaComparable, TupleElement},
    variant::vcf::VCFConstants,
};
use std::sync::Arc;

#[derive(Debug)]
pub struct VariantContextBuilder {
    pub(super) source: Option<String>,
    pub(super) contig: Option<String>,
    pub(super) start: i64,
    pub(super) stop: i64,
    pub(super) alleles: Option<Vec<Allele>>,
    pub(super) id: Option<String>,
    pub(super) genotypes: Option<Arc<GenotypesContext>>,
    no_genotypes: bool,
    pub(super) log_error: f64,
    pub(super) filters: Option<Vec<Option<String>>>,
    pub(super) attributes: Option<VariantAttributes>,
    info_keys: Vec<String>,
    info_capacity: usize,
    pub(super) fully_decoded: bool,
    pub(super) checks: [bool; 3],
    filters_modifiable: bool,
    immutable_pass: bool,
}
impl Default for VariantContextBuilder {
    fn default() -> Self {
        Self::new()
    }
}
impl VariantContextBuilder {
    pub fn new() -> Self {
        Self {
            source: None,
            contig: None,
            start: -1,
            stop: -1,
            alleles: None,
            id: Some(VCFConstants::EMPTY_ID_FIELD.into()),
            genotypes: None,
            no_genotypes: false,
            log_error: VariantContext::NO_LOG10_PERROR,
            filters: None,
            attributes: None,
            info_keys: Vec::new(),
            info_capacity: 0,
            fully_decoded: false,
            checks: [false; 3],
            filters_modifiable: false,
            immutable_pass: false,
        }
    }
    pub fn withLocation(
        source: impl Into<String>,
        contig: impl Into<String>,
        start: i64,
        stop: i64,
        alleles: impl Into<Vec<Allele>>,
    ) -> Self {
        let mut b = Self::new();
        b.source = Some(source.into());
        b.contig = Some(contig.into());
        b.start = start;
        b.stop = stop;
        b.alleles(alleles);
        b
    }
    pub fn fromVariant(parent: &VariantContext) -> Self {
        let mut b = Self::new();
        b.source = parent.getSource().map(str::to_owned);
        b.contig = Some(parent.getContig().to_owned());
        b.start = i64::from(parent.getStart());
        b.stop = i64::from(parent.getEnd());
        b.id = Some(parent.getID().to_owned());
        b.log_error = parent.getLog10PError();
        b.fully_decoded = parent.isFullyDecoded();
        b.genotypes = parent.genotypes.clone();
        b.alleles = Some(parent.getAlleles().to_vec());
        b.set_attributes(parent.getAttributes().clone(), parent.info_order.clone());
        if parent.filtersWereApplied() {
            b.filters(&parent.filter_order);
        }
        b
    }
    pub fn fromOptionalVariant(parent: Option<&VariantContext>) -> Result<Self, Error> {
        parent.map(Self::fromVariant).ok_or_else(|| {
            Error::argument(
            "BUG: VariantContextBuilder parent argument cannot be null in VariantContextBuilder")
        })
    }
    pub fn fromBuilder(parent: &Self) -> Self {
        let mut b = Self::new();
        b.source = parent.source.clone();
        b.contig = parent.contig.clone();
        b.start = parent.start;
        b.stop = parent.stop;
        b.id = parent.id.clone();
        b.log_error = parent.log_error;
        b.alleles = parent.alleles.clone();
        b.genotypes = parent.genotypes.clone();
        b.no_genotypes = parent.no_genotypes;
        b.fully_decoded = parent.fully_decoded;
        b.set_attributes(
            parent.attributes.clone().unwrap_or_default(),
            parent.info_order(),
        );
        if let Some(filters) = &parent.filters {
            b.set_filters(filters.clone());
        }
        b
    }
    pub fn fromOptionalBuilder(parent: Option<&Self>) -> Result<Self, Error> {
        parent.map(Self::fromBuilder).ok_or_else(|| {
            Error::argument(
                "BUG: VariantContext parent argument cannot be null in VariantContextBuilder",
            )
        })
    }
    pub fn copy(&self) -> Self {
        Self::fromBuilder(self)
    }
    pub fn getContig(&self) -> Option<&str> {
        self.contig.as_deref()
    }
    pub fn getStart(&self) -> i64 {
        self.start
    }
    pub fn getStop(&self) -> i64 {
        self.stop
    }
    pub fn getID(&self) -> Option<&str> {
        self.id.as_deref()
    }
    pub fn getGenotypes(&self) -> Option<&GenotypesContext> {
        if self.no_genotypes {
            None
        } else {
            self.genotypes
                .as_deref()
                .or(Some(GenotypesContext::NO_GENOTYPES))
        }
    }
    pub fn getFilters(&self) -> Option<&[Option<String>]> {
        self.filters.as_deref()
    }
    pub fn getAttributes(&self) -> Option<&VariantAttributes> {
        self.attributes.as_ref()
    }
    pub fn alleles(&mut self, alleles: impl Into<Vec<Allele>>) -> &mut Self {
        self.allelesOptional(Some(alleles.into()))
    }
    pub fn allelesOptional(&mut self, alleles: Option<Vec<Allele>>) -> &mut Self {
        self.alleles = alleles;
        self.checks[Check::ALLELES as usize] = true;
        self
    }
    pub fn alleleStrings(
        &mut self,
        strings: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<&mut Self, Error> {
        let alleles = strings
            .into_iter()
            .enumerate()
            .map(|(i, s)| Allele::create(s.as_ref(), i == 0))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self.alleles(alleles))
    }
    pub fn getAlleles(&self) -> Result<Vec<Allele>, Error> {
        self.alleles.clone().ok_or_else(|| {
            Error::null("Cannot invoke \"java.util.Collection.toArray()\" because \"c\" is null")
        })
    }
    pub fn attributes<'a>(
        &mut self,
        attributes: impl Into<Option<&'a VariantAttributes>>,
    ) -> &mut Self {
        let map = attributes.into().cloned().unwrap_or_default();
        let keys = Self::unordered_keys(&map);
        self.set_attributes(map, keys)
    }
    // A Rust HashMap supplied by a caller has no insertion order. Break
    // bucket ties in UTF-16 order for that API. Codecs retain source order.
    fn unordered_keys(map: &VariantAttributes) -> Vec<String> {
        let mut keys: Vec<_> = map.keys().cloned().collect();
        keys.sort_by(|a, b| a.javaCompareTo(b).cmp(&0));
        keys
    }
    fn set_attributes(&mut self, map: VariantAttributes, keys: Vec<String>) -> &mut Self {
        // HashMap.putAll sizes an empty target from floor(n / 0.75) + 1.
        self.info_capacity = if keys.is_empty() {
            0
        } else {
            (keys.len() * 4 / 3 + 1).next_power_of_two()
        };
        self.attributes = Some(map);
        self.info_keys = keys;
        self
    }
    // Preserve iteration order through both the source HashMap and the
    // builder copy. The first map is constructed with individual put calls.
    pub(crate) fn decoded_attributes(
        &mut self,
        map: VariantAttributes,
        mut keys: Vec<String>,
        initial_capacity: usize,
    ) -> &mut Self {
        let capacity = initial_capacity
            .max((keys.len() * 4).div_ceil(3))
            .next_power_of_two();
        Self::order_buckets(&mut keys, capacity);
        self.set_attributes(map, keys)
    }
    fn order_buckets(keys: &mut [String], capacity: usize) {
        keys.sort_by_key(|key| {
            let hash = key.as_str().javaHashCode() as u32;
            (hash ^ (hash >> 16)) as usize & (capacity - 1)
        });
    }
    pub(super) fn info_order(&self) -> Vec<String> {
        let mut keys = self.info_keys.clone();
        if !keys.is_empty() {
            Self::order_buckets(&mut keys, self.info_capacity);
        }
        keys
    }
    fn append_key(&mut self, key: String) {
        self.info_keys.push(key);
        if self.info_capacity == 0 {
            self.info_capacity = 16;
        }
        if self.info_keys.len() * 4 > self.info_capacity * 3 {
            self.info_capacity *= 2;
        }
    }
    pub fn putAttributes<'a>(
        &mut self,
        attributes: impl Into<Option<&'a VariantAttributes>>,
    ) -> &mut Self {
        self.attributes.get_or_insert_with(VariantAttributes::new);
        if let Some(map) = attributes.into() {
            let keys = Self::unordered_keys(map);
            if self.info_capacity == 0 {
                return self.set_attributes(map.clone(), keys);
            }
            for key in keys {
                self.attribute(&key, map[&key].clone());
            }
        }
        self
    }
    pub fn attribute(
        &mut self,
        key: impl Into<String>,
        value: impl Into<VariantAttribute>,
    ) -> &mut Self {
        let key = key.into();
        if self
            .attributes
            .get_or_insert_with(VariantAttributes::new)
            .insert(key.clone(), value.into())
            .is_none()
        {
            self.append_key(key);
        }
        self
    }
    pub fn rmAttribute(&mut self, key: &str) -> &mut Self {
        self.attributes
            .get_or_insert_with(VariantAttributes::new)
            .remove(key);
        self.info_keys.retain(|k| k != key);
        self
    }
    pub fn rmAttributes(&mut self, keys: impl IntoIterator<Item = impl AsRef<str>>) -> &mut Self {
        let values = self.attributes.get_or_insert_with(VariantAttributes::new);
        for key in keys {
            values.remove(key.as_ref());
        }
        self.info_keys.retain(|k| values.contains_key(k));
        self
    }
    fn set_filters(&mut self, filters: Vec<Option<String>>) -> &mut Self {
        self.filters = Some(filters);
        self.filters_modifiable = true;
        self.immutable_pass = false;
        self.checks[Check::FILTERS as usize] = true;
        self
    }
    pub fn filters(&mut self, filters: impl IntoIterator<Item = impl AsRef<str>>) -> &mut Self {
        self.filtersOptional(Some(
            filters
                .into_iter()
                .map(|s| Some(s.as_ref().to_owned()))
                .collect(),
        ))
    }
    pub fn filtersOptional(&mut self, filters: Option<Vec<Option<String>>>) -> &mut Self {
        let Some(values) = filters else {
            return self.unfiltered();
        };
        let mut ordered = Vec::with_capacity(values.len());
        for value in values {
            if !ordered.contains(&value) {
                ordered.push(value);
            }
        }
        self.set_filters(ordered)
    }
    /// The single-filter overload does not by itself enable validation.
    pub fn filter<'a>(&mut self, filter: impl Into<Option<&'a str>>) -> Result<&mut Self, Error> {
        if self.filters_modifiable && self.immutable_pass {
            return Err(Error::without_message(
                "java.lang.UnsupportedOperationException",
            ));
        }
        self.filters_modifiable = true;
        self.immutable_pass = false;
        let value = filter.into().map(str::to_owned);
        let values = self.filters.get_or_insert_with(Vec::new);
        if !values.contains(&value) {
            values.push(value);
        }
        Ok(self)
    }
    pub fn passFilters(&mut self) -> &mut Self {
        self.filters = Some(Vec::new());
        self.immutable_pass = true;
        self.checks[Check::FILTERS as usize] = true;
        self
    }
    pub fn unfiltered(&mut self) -> &mut Self {
        self.filters = None;
        self.filters_modifiable = false;
        self.immutable_pass = false;
        self
    }
    pub fn genotypes(&mut self, genotypes: impl Into<Option<GenotypesContext>>) -> &mut Self {
        let Some(mut g) = genotypes.into() else {
            return self.noGenotypes();
        };
        g.immutable();
        self.checks[Check::GENOTYPES as usize] = true;
        self.genotypesNoValidation(g)
    }
    pub fn genotypesNoValidation(
        &mut self,
        genotypes: impl Into<Option<GenotypesContext>>,
    ) -> &mut Self {
        self.genotypes = genotypes.into().map(Arc::new);
        self.no_genotypes = self.genotypes.is_none();
        self
    }
    pub fn genotypeList(
        &mut self,
        genotypes: impl IntoIterator<Item = impl Into<Arc<Genotype>>>,
    ) -> &mut Self {
        self.genotypes(GenotypesContext::fromGenotypes(
            genotypes.into_iter().map(Into::into).collect(),
        ))
    }
    pub fn noGenotypes(&mut self) -> &mut Self {
        self.genotypesNoValidation(None)
    }
    pub fn id<'a>(&mut self, id: impl Into<Option<&'a str>>) -> &mut Self {
        self.id = id.into().map(str::to_owned);
        self
    }
    pub fn noID(&mut self) -> &mut Self {
        self.id(VCFConstants::EMPTY_ID_FIELD)
    }
    pub fn log10PError(&mut self, error: f64) -> &mut Self {
        self.log_error = error;
        self
    }
    pub fn source<'a>(&mut self, source: impl Into<Option<&'a str>>) -> &mut Self {
        self.source = source.into().map(str::to_owned);
        self
    }
    pub fn loc<'a>(
        &mut self,
        contig: impl Into<Option<&'a str>>,
        start: i64,
        stop: i64,
    ) -> &mut Self {
        self.chr(contig).start(start).stop(stop)
    }
    pub fn chr<'a>(&mut self, contig: impl Into<Option<&'a str>>) -> &mut Self {
        self.contig = contig.into().map(str::to_owned);
        self
    }
    pub fn start(&mut self, start: i64) -> &mut Self {
        self.start = start;
        self
    }
    pub fn stop(&mut self, stop: i64) -> &mut Self {
        self.stop = stop;
        self
    }
    pub fn computeEndFromAlleles(
        &mut self,
        alleles: &[Allele],
        start: i32,
    ) -> Result<&mut Self, Error> {
        self.computeEndFromAllelesWithSymbolicEnd(alleles, start, -1)
    }
    pub fn computeEndFromAllelesWithSymbolicEnd(
        &mut self,
        alleles: &[Allele],
        start: i32,
        endForSymbolicAlleles: i32,
    ) -> Result<&mut Self, Error> {
        let end =
            VariantContextUtils::computeEndFromAlleles(alleles, start, endForSymbolicAlleles)?;
        Ok(self.stop(i64::from(end)))
    }
    pub fn isFullyDecoded(&self) -> bool {
        self.fully_decoded
    }
    pub fn fullyDecoded(&mut self, decoded: bool) -> &mut Self {
        self.fully_decoded = decoded;
        self
    }
    pub fn make(&mut self) -> Result<VariantContext, Error> {
        self.makeWithOptions(false)
    }
    /// The boolean overload preserves the builder's modifier state. Rust
    /// snapshots filters and attributes even when true, so later builder
    /// edits cannot mutate previously emitted records through shared maps.
    pub fn makeWithOptions(&mut self, leaveModifyableAsIs: bool) -> Result<VariantContext, Error> {
        if !leaveModifyableAsIs {
            self.filters_modifiable = false;
        }
        if let Some(g) = self.genotypes.as_mut().filter(|g| g.isMutable()) {
            if let Some(unique) = Arc::get_mut(g) {
                unique.immutable();
            } else {
                let mut copy = GenotypesContext::copy(g)?;
                copy.immutable();
                *g = Arc::new(copy);
            }
        }
        VariantContext::build(self)
    }
}
