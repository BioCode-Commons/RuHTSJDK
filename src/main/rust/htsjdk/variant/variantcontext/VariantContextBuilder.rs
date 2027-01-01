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
//! for alleles, genotypes, and filters. Ordinary records own their attributes
//! and share immutable genotype collections without forcing lazy decoding.
//! Use `makeShared(true)` for Java's mutable builder semantics, including
//! changes observable through earlier records.
#![allow(non_snake_case)]
use super::{
    Allele, Genotype, GenotypesContext, VariantAttribute, VariantAttributes, VariantContext,
    VariantContextError as Error, VariantContextUtils, VariantValidation as Check,
};
use crate::htsjdk::{
    samtools::util::{JavaComparable, TupleElement},
    variant::vcf::VCFConstants,
};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

#[derive(Debug)]
pub struct VariantContextBuilder {
    pub(super) source: Option<String>,
    pub(super) contig: Option<Arc<str>>,
    pub(super) start: i64,
    pub(super) stop: i64,
    // Immutable snapshots can share their slice. Explicit replacements
    // detach it and getters still return their own mutable vector.
    pub(super) alleles: Option<Arc<[Allele]>>,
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
    attributes_modifiable: bool,
    immutable_attributes: bool,
    attribute_link: Weak<Mutex<InfoMap>>,
    filter_link: Weak<Mutex<FilterSet>>,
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
            attributes_modifiable: false,
            immutable_attributes: false,
            attribute_link: Weak::new(),
            filter_link: Weak::new(),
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
        b.contig = Some(Arc::from(Into::<String>::into(contig)));
        b.start = start;
        b.stop = stop;
        b.alleles(alleles);
        // The location constructor installs Collections.emptyMap(). The
        // no-argument constructor leaves the field null.
        b.attributes = Some(VariantAttributes::new());
        b.immutable_attributes = true;
        b
    }
    pub fn fromVariant(parent: &VariantContext) -> Self {
        Self::from_parts(parent, parent.getAttributes().clone(), parent.info_order.clone())
    }

    /// Equivalent to fromVariant(parent) followed by attributes(values).
    /// Keep bulk replacement ordering without cloning the discarded map.
    pub fn fromVariantWithAttributes(
        parent: &VariantContext,
        values: &VariantAttributes,
    ) -> Self {
        Self::from_parts(parent, values.clone(), Self::unordered_keys(values))
    }

    fn from_parts(parent: &VariantContext, values: VariantAttributes, keys: Vec<String>) -> Self {
        let mut b = Self::new();
        b.source = parent.getSource().map(str::to_owned);
        b.contig = Some(Arc::clone(&parent.contig));
        b.start = i64::from(parent.getStart());
        b.stop = i64::from(parent.getEnd());
        if parent.getID() != VCFConstants::EMPTY_ID_FIELD {
            b.id = Some(parent.getID().to_owned());
        }
        b.log_error = parent.getLog10PError();
        b.fully_decoded = parent.isFullyDecoded();
        b.genotypes = parent.genotypes.clone();
        b.alleles = Some(Arc::clone(&parent.alleles));
        b.set_attributes(values, keys);
        if parent.filtersWereApplied() {
            b.set_filters(
                parent
                    .filter_values()
                    .map(|f| f.map(str::to_owned))
                    .collect(),
            );
        }
        b
    }
    /// Equivalent to fromVariant when the caller surrenders the original site.
    /// Genotypes retain their existing ownership and lazy decoding behavior.
    pub fn fromOwnedVariant(mut parent: VariantContext) -> Self {
        let keys = std::mem::take(&mut parent.info_order);
        let values = parent.mutable_common_info().take_attributes();
        Self::from_parts(&parent, values, keys)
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
    /// Java's raw getAttributes() view. A direct write bypasses the
    /// copy-on-write step of attribute(), even after makeShared(false).
    pub fn getAttributesMut(&mut self) -> Option<VariantBuilderAttributes<'_>> {
        self.attributes.as_ref()?;
        Some(VariantBuilderAttributes { builder: self })
    }
    /// Java's raw getFilters() view. A missing set means filters were not
    /// applied. A PASS set from passFilters() rejects direct additions.
    pub fn getFiltersMut(&mut self) -> Option<VariantBuilderFilters<'_>> {
        self.filters.as_ref()?;
        Some(VariantBuilderFilters {
            builder: self,
            record: None,
        })
    }
    pub fn alleles(&mut self, alleles: impl Into<Vec<Allele>>) -> &mut Self {
        self.allelesOptional(Some(alleles.into()))
    }
    pub fn allelesOptional(&mut self, alleles: Option<Vec<Allele>>) -> &mut Self {
        self.alleles = alleles.map(Arc::from);
        self.checks[Check::ALLELES as usize] = true;
        self
    }
    // The decoder and its deferred reader have the same immutable input.
    // Keep validation identical to allelesOptional(Some(...)).
    pub(crate) fn shared_alleles(&mut self, alleles: Arc<[Allele]>) -> &mut Self {
        self.alleles = Some(alleles);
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
        self.alleles.as_deref().map(<[Allele]>::to_vec).ok_or_else(|| {
            Error::null("Cannot invoke \"java.util.Collection.toArray()\" because \"c\" is null")
        })
    }
    pub fn attributes<'a>(
        &mut self,
        attributes: impl Into<Option<&'a VariantAttributes>>,
    ) -> &mut Self {
        self.attributesOwned(attributes.into().cloned().unwrap_or_default())
    }

    /// Move a completed map through the same key ordering as attributes().
    pub fn attributesOwned(&mut self, map: VariantAttributes) -> &mut Self {
        let keys = Self::unordered_keys(&map);
        self.set_attributes(map, keys)
    }
    // A Rust HashMap supplied by a caller has no insertion order. Break
    // bucket ties in UTF-16 order for that API. Codecs retain source order.
    fn unordered_keys(map: &VariantAttributes) -> Vec<String> {
        let mut keys: Vec<_> = map.keys().cloned().collect();
        if keys.iter().all(|key| key.is_ascii()) {
            // ASCII byte order agrees with Java UTF-16 code unit order.
            keys.sort();
        } else {
            keys.sort_by(|a, b| a.javaCompareTo(b).cmp(&0));
        }
        keys
    }
    fn set_attributes(&mut self, map: VariantAttributes, keys: Vec<String>) -> &mut Self {
        // HashMap.putAll sizes an empty target from floor(n / 0.75) + 1.
        self.info_capacity = Self::copy_capacity(keys.len());
        self.attribute_link = Weak::new();
        self.attributes_modifiable = true;
        self.immutable_attributes = false;
        self.attributes = Some(map);
        self.info_keys = keys;
        self
    }
    // Preserve iteration order through both the source HashMap and the
    // builder copy. The first map is constructed with individual put calls.
    pub(crate) fn decoded_attributes(
        &mut self,
        map: VariantAttributes,
        keys: Vec<String>,
        initial_capacity: usize,
    ) -> &mut Self {
        let capacity = initial_capacity
            .max((keys.len() * 4).div_ceil(3))
            .next_power_of_two();
        self.set_attributes(map, keys);
        // The final stable bucket sort repeats the source ordering when
        // capacities match. Different capacities can reorder collisions.
        if capacity != self.info_capacity {
            Self::order_buckets(&mut self.info_keys, capacity);
        }
        self
    }
    fn order_buckets(keys: &mut [String], capacity: usize) {
        let bucket = |key: &String| {
            let hash = key.as_str().javaHashCode() as u32;
            (hash ^ (hash >> 16)) as usize & (capacity - 1)
        };
        if keys.len() < 16 {
            // Cache each bucket once, even for tiny INFO maps. Strict
            // comparison keeps source order for colliding Java hash codes.
            if keys.len() < 2 {
                return;
            }
            let mut slots = [0usize; 16];
            for i in 0..keys.len() {
                let value = bucket(&keys[i]);
                let mut dest = i;
                while dest > 0 && slots[dest - 1] > value {
                    dest -= 1;
                    slots[dest + 1] = slots[dest];
                }
                slots[dest] = value;
                if dest < i {
                    keys[dest..=i].rotate_right(1);
                }
            }
        } else if capacity <= 256 && keys.len() <= 256 {
            // Stable counting sort for dense INFO. A destination is the
            // bucket start plus the number of earlier keys in that bucket.
            // Moving the destination with each swap preserves collision ties.
            let mut slots = [0u16; 256];
            let mut starts = [0u16; 256];
            let mut sorted = true;
            let mut last = 0;
            for (slot, key) in slots.iter_mut().zip(keys.iter()) {
                let index = bucket(key);
                sorted &= last <= index;
                last = index;
                *slot = index as u16;
                starts[index] += 1;
            }
            if sorted {
                return;
            }
            let mut next = 0;
            for count in &mut starts[..capacity] {
                let size = *count;
                *count = next;
                next += size;
            }
            for slot in &mut slots[..keys.len()] {
                let start = &mut starts[*slot as usize];
                *slot = *start;
                *start += 1;
            }
            for i in 0..keys.len() {
                while slots[i] as usize != i {
                    let j = slots[i] as usize;
                    keys.swap(i, j);
                    slots.swap(i, j);
                }
            }
        } else if !keys.iter().map(bucket).is_sorted() {
            keys.sort_by_cached_key(bucket);
        }
    }
    fn copy_capacity(len: usize) -> usize {
        if len == 0 {
            0
        } else {
            (len * 4 / 3 + 1).next_power_of_two()
        }
    }
    pub(super) fn order_copied_keys(keys: &mut [String]) {
        if keys.len() > 1 {
            Self::order_buckets(keys, Self::copy_capacity(keys.len()));
        }
    }
    fn info_order(&self) -> Vec<String> {
        self.ordered_info_keys(self.info_keys.clone())
    }
    fn ordered_info_keys(&self, mut keys: Vec<String>) -> Vec<String> {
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
    /// Use tryPutAttributes to detect attempts to write directly into the
    /// immutable empty map supplied by the location constructor.
    pub fn putAttributes<'a>(
        &mut self,
        attributes: impl Into<Option<&'a VariantAttributes>>,
    ) -> &mut Self {
        // Unlike attribute(), putAttributes calls putAll directly, including
        // after make(false). The original map can still be visible to a record.
        self.attributes_modifiable = true;
        self.attributes.get_or_insert_with(VariantAttributes::new);
        if let Some(map) = attributes.into().filter(|map| !map.is_empty()) {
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
    pub fn tryPutAttributes<'a>(
        &mut self,
        attributes: impl Into<Option<&'a VariantAttributes>>,
    ) -> Result<&mut Self, Error> {
        let attributes = attributes.into();
        if self.immutable_attributes && attributes.is_some_and(|map| !map.is_empty()) {
            return Err(Error::without_message(
                "java.lang.UnsupportedOperationException",
            ));
        }
        Ok(self.putAttributes(attributes))
    }
    /// A null or empty putAttributes call can mark the constructor's
    /// immutable map as modifiable without actually replacing it.
    pub fn tryAttribute(
        &mut self,
        key: impl Into<String>,
        value: impl Into<VariantAttribute>,
    ) -> Result<&mut Self, Error> {
        if self.immutable_attributes && self.attributes_modifiable {
            return Err(Error::without_message(
                "java.lang.UnsupportedOperationException",
            ));
        }
        Ok(self.attribute(key, value))
    }
    pub fn attribute(
        &mut self,
        key: impl Into<String>,
        value: impl Into<VariantAttribute>,
    ) -> &mut Self {
        self.prepare_attributes();
        self.immutable_attributes = false;
        self.put_raw(key.into(), value.into());
        self
    }
    fn put_raw(&mut self, key: String, value: VariantAttribute) -> Option<VariantAttribute> {
        let previous = self
            .attributes
            .get_or_insert_with(VariantAttributes::new)
            .insert(key.clone(), value);
        if previous.is_none() {
            self.append_key(key);
        }
        self.publish_attributes();
        previous
    }
    pub fn rmAttribute(&mut self, key: &str) -> &mut Self {
        self.prepare_attributes();
        self.attributes
            .get_or_insert_with(VariantAttributes::new)
            .remove(key);
        self.info_keys.retain(|k| k != key);
        self.publish_attributes();
        self
    }
    pub fn rmAttributes(&mut self, keys: impl IntoIterator<Item = impl AsRef<str>>) -> &mut Self {
        self.prepare_attributes();
        let values = self.attributes.get_or_insert_with(VariantAttributes::new);
        for key in keys {
            values.remove(key.as_ref());
        }
        self.info_keys.retain(|k| values.contains_key(k));
        self.publish_attributes();
        self
    }
    fn set_filters(&mut self, filters: Vec<Option<String>>) -> &mut Self {
        self.filter_link = Weak::new();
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
        if !self.filters_modifiable {
            self.filter_link = Weak::new();
        }
        self.filters_modifiable = true;
        self.immutable_pass = false;
        let value = filter.into().map(str::to_owned);
        let values = self.filters.get_or_insert_with(Vec::new);
        if !values.contains(&value) {
            values.push(value);
            if let Some(link) = self.filter_link.upgrade() {
                locked(&link).clone_from(&self.filters);
            }
        }
        Ok(self)
    }
    pub fn passFilters(&mut self) -> &mut Self {
        self.filter_link = Weak::new();
        self.filters = Some(Vec::new());
        self.immutable_pass = true;
        self.checks[Check::FILTERS as usize] = true;
        self
    }
    pub fn unfiltered(&mut self) -> &mut Self {
        self.filter_link = Weak::new();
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
    /// Equivalent to setting the parent's immutable genotypes again after
    /// fromVariant or fromOwnedVariant. Keep the shared collection and let
    /// make validate its alleles, including any still-lazy VCF fields.
    pub fn validateInheritedGenotypes(&mut self) -> &mut Self {
        self.checks[Check::GENOTYPES as usize] = true;
        self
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
        self.contig = contig.into().map(Arc::from);
        self
    }
    pub(crate) fn shared_chr(&mut self, contig: Arc<str>) -> &mut Self {
        self.contig = Some(contig);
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
    /// Use `makeShared(true)` to observe those edits.
    pub fn makeWithOptions(&mut self, leaveModifyableAsIs: bool) -> Result<VariantContext, Error> {
        if !leaveModifyableAsIs {
            self.attributes_modifiable = false;
            self.filters_modifiable = false;
        }
        VariantContext::build(self, self.attributes.clone(), self.info_order())
    }

    /// Equivalent to calculateChromosomeCountsForBuilder followed by makeOwned.
    /// Both snapshots are validated. Counts depend on the genotypes and alleles
    /// only, so the existing INFO map can move through the intermediate site.
    pub fn makeOwnedWithChromosomeCounts(
        mut self,
        removeStaleValues: bool,
    ) -> Result<VariantContext, Error> {
        let attributes = self.attributes.take();
        let keys = std::mem::take(&mut self.info_keys);
        let mut site = VariantContext::build(&self, attributes, self.ordered_info_keys(keys))?;
        let mut attributes = site.mutable_common_info().take_attributes();
        let count_keys = [
            VCFConstants::ALLELE_COUNT_KEY,
            VCFConstants::ALLELE_FREQUENCY_KEY,
            VCFConstants::ALLELE_NUMBER_KEY,
        ];
        let was_present = count_keys.map(|key| attributes.contains_key(key));
        VariantContextUtils::calculateChromosomeCounts(&site, &mut attributes, removeStaleValues)?;
        let mut keys = site.info_order;
        let mut added = false;
        for (key, old) in count_keys.into_iter().zip(was_present) {
            match (old, attributes.contains_key(key)) {
                (true, false) => keys.retain(|k| k != key),
                (false, true) => {
                    keys.push(key.to_owned());
                    added = true;
                }
                _ => {}
            }
        }
        // attributes(&map) sorts by UTF-16, then makes a stable hash-bucket
        // sort. The first snapshot has already grouped most of these keys.
        // Preserve its owned strings, recomputing order only within each tie.
        if !keys.is_empty() {
            let capacity = Self::copy_capacity(keys.len());
            if added || capacity != self.info_capacity {
                Self::order_buckets(&mut keys, capacity);
            }
            let bucket = |key: &str| {
                let h = key.javaHashCode() as u32;
                (h ^ (h >> 16)) as usize & (capacity - 1)
            };
            let mut start = 0;
            let mut current = bucket(&keys[0]);
            for i in 1..keys.len() {
                let next = bucket(&keys[i]);
                if next != current {
                    keys[start..i].sort_unstable_by(|a, b| a.javaCompareTo(b).cmp(&0));
                    current = next;
                    start = i;
                }
            }
            keys[start..].sort_unstable_by(|a, b| a.javaCompareTo(b).cmp(&0));
        }
        self.build_owned(Some(attributes), keys)
    }

    // Validation and key ordering are identical to a snapshot. The caller
    // has surrendered the builder, so its strings and shared slice can move.
    fn build_owned(
        mut self,
        attributes: Option<VariantAttributes>,
        keys: Vec<String>,
    ) -> Result<VariantContext, Error> {
        let id = self.id.take();
        let source = self.source.take();
        let alleles = self.alleles.take();
        VariantContext::build_parts(&self, attributes, keys, id, source, alleles)
    }

    // A mutable collection shared with another builder must stay mutable
    // there. Already immutable collections, including lazy ones, stay shared.
    fn prepare_owned_genotypes(&mut self) -> Result<(), Error> {
        if let Some(g) = self.genotypes.as_mut() {
            if g.isMutable() && Arc::get_mut(g).is_none() {
                *g = Arc::new(GenotypesContext::copy(g)?);
            }
        }
        Ok(())
    }

    /// Consume a single-use builder without copying INFO values or key strings.
    pub fn makeOwned(mut self) -> Result<VariantContext, Error> {
        self.prepare_owned_genotypes()?;
        let attributes = self.attributes.take();
        let keys = std::mem::take(&mut self.info_keys);
        let keys = self.ordered_info_keys(keys);
        self.build_owned(attributes, keys)
    }
}

// A builder owns its maps so its borrowed getters remain valid. A live
// view is allocated only on request. Weak links let ordinary builders
// release all view state as soon as the last shared record goes away.
type FilterSet = Option<Vec<Option<String>>>;

#[derive(Debug, Default)]
struct InfoMap {
    values: VariantAttributes,
    keys: Vec<String>,
    capacity: usize,
}

fn locked<T>(source: &Mutex<T>) -> MutexGuard<'_, T> {
    source.lock().unwrap_or_else(|e| e.into_inner())
}

impl VariantContextBuilder {
    fn prepare_attributes(&mut self) {
        if !self.attributes_modifiable {
            self.attribute_link = Weak::new();
            self.attributes_modifiable = true;
            self.immutable_attributes = false;
            // HashMap's copy constructor uses the current iteration order
            // and sizes its buckets from the remaining entries.
            self.info_keys = self.info_order();
            self.info_capacity = if self.info_keys.is_empty() {
                0
            } else {
                (self.info_keys.len() * 4 / 3 + 1).next_power_of_two()
            };
        }
    }

    fn current_attributes(&self) -> InfoMap {
        InfoMap {
            values: self.attributes.clone().unwrap_or_default(),
            keys: self.info_keys.clone(),
            capacity: self.info_capacity,
        }
    }

    fn publish_attributes(&self) {
        if let Some(link) = self.attribute_link.upgrade() {
            *locked(&link) = self.current_attributes();
        }
    }

    /// Java's `make(true)` shares nonempty INFO maps and mutable filter sets.
    /// Use `makeShared(true)` when subsequent edits must remain visible to
    /// previously created variants. Use `makeShared(false)` for a record
    /// whose builder will copy the collections before ordinary edits.
    /// The `putAttributes` bulk overload bypasses that copy in both modes.
    ///
    /// The shared view owns all fixed fields. Replacing a collection on one
    /// side leaves the other side attached to its original collection.
    pub fn makeShared(&mut self, leaveModifyableAsIs: bool) -> Result<SharedVariantContext, Error> {
        let record = self.makeWithOptions(leaveModifyableAsIs)?;
        // CommonInfo substitutes its own empty map when given no entries.
        let attributes = if record.getAttributes().is_empty() {
            Arc::new(Mutex::new(InfoMap::default()))
        } else if let Some(link) = self.attribute_link.upgrade() {
            link
        } else {
            let link = Arc::new(Mutex::new(self.current_attributes()));
            self.attribute_link = Arc::downgrade(&link);
            link
        };
        let filters = if let Some(link) = self.filter_link.upgrade() {
            link
        } else {
            let link = Arc::new(Mutex::new(self.filters.clone()));
            if self.filters.is_some() && !self.immutable_pass {
                self.filter_link = Arc::downgrade(&link);
            }
            link
        };
        Ok(SharedVariantContext {
            record,
            attributes,
            filters,
            immutable_pass: self.immutable_pass,
            record_filter_capacity: 0,
        })
    }
}

/// A variant with Java-style sharing of the builder's live collections.
///
/// Read a coherent owned record with [Self::snapshot]. Pass the originating
/// builder to record-side mutations so its borrowed getters stay up to date.
/// A collection that has been detached no longer affects the builder, but
/// still updates any other records that share that particular collection.
#[derive(Debug)]
pub struct SharedVariantContext {
    record: VariantContext,
    attributes: Arc<Mutex<InfoMap>>,
    filters: Arc<Mutex<FilterSet>>,
    immutable_pass: bool,
    record_filter_capacity: u32,
}

impl SharedVariantContext {
    pub fn snapshot(&self) -> VariantContext {
        let mut record = self.record.clone();
        let info = locked(&self.attributes);
        record
            .mutable_common_info()
            .setAttributes(Some(&info.values));
        record.info_order.clone_from(&info.keys);
        if !record.info_order.is_empty() {
            VariantContextBuilder::order_buckets(&mut record.info_order, info.capacity);
        }
        let filters = locked(&self.filters);
        (record.filter_order, record.null_filter) =
            VariantContext::collect_filters(filters.iter().flatten());
        let names = filters
            .as_ref()
            .map(|_| record.filter_order.iter().cloned().collect());
        record.mutable_common_info().replace_filters(names);
        record
    }

    /// The mutable set returned by getFiltersMaybeNull(). Unlike addFilter,
    /// direct Set.add returns false when a filter is already present.
    pub fn getFiltersMaybeNullMut<'a>(
        &'a mut self,
        builder: &'a mut VariantContextBuilder,
    ) -> Option<VariantBuilderFilters<'a>> {
        locked(&self.filters).as_ref()?;
        Some(VariantBuilderFilters {
            builder,
            record: Some(self),
        })
    }

    fn refresh_builder(&self, builder: &mut VariantContextBuilder, info: &InfoMap) {
        if builder
            .attribute_link
            .ptr_eq(&Arc::downgrade(&self.attributes))
        {
            builder.attributes = Some(info.values.clone());
            builder.info_keys.clone_from(&info.keys);
            builder.info_capacity = info.capacity;
        }
    }

    /// The three-argument CommonInfo.putAttribute overload. Set
    /// `allowOverwrites` to false for the two-argument overload.
    pub fn putAttribute(
        &mut self,
        builder: &mut VariantContextBuilder,
        key: impl Into<String>,
        value: impl Into<VariantAttribute>,
        allowOverwrites: bool,
    ) -> Result<(), Error> {
        let key = key.into();
        let value = value.into();
        let mut info = locked(&self.attributes);
        if !allowOverwrites && info.values.contains_key(&key) {
            return Err(Error::state(format!(
                "Attempting to overwrite key->value binding: key = {key} this = {}",
                self.record.getCommonInfo()
            )));
        }
        if info.values.insert(key.clone(), value).is_none() {
            info.keys.push(key);
            if info.capacity == 0 {
                info.capacity = 16;
            }
            if info.keys.len() * 4 > info.capacity * 3 {
                info.capacity *= 2;
            }
        }
        self.refresh_builder(builder, &info);
        Ok(())
    }

    pub fn removeAttribute(&mut self, builder: &mut VariantContextBuilder, key: &str) {
        let mut info = locked(&self.attributes);
        info.values.remove(key);
        info.keys.retain(|k| k != key);
        self.refresh_builder(builder, &info);
    }

    /// CommonInfo.clearAttributes replaces the map rather than clearing
    /// the object that the originating builder still holds.
    pub fn clearAttributes(&mut self) {
        self.attributes = Arc::new(Mutex::new(InfoMap::default()));
    }

    pub fn setAttributes(&mut self, values: Option<&VariantAttributes>) {
        let mut temp = VariantContextBuilder::new();
        temp.attributes(values);
        self.attributes = Arc::new(Mutex::new(temp.current_attributes()));
    }

    pub fn addFilter(
        &mut self,
        builder: &mut VariantContextBuilder,
        name: &str,
    ) -> Result<(), Error> {
        let mut filters = locked(&self.filters);
        let names = filters.get_or_insert_with(Vec::new);
        if names.iter().any(|n| n.as_deref() == Some(name)) {
            return Err(Error::argument(format!(
                "BUG: Attempting to add duplicate filter {name} at {}",
                self.record.getCommonInfo()
            )));
        }
        if self.immutable_pass {
            return Err(Error::without_message(
                "java.lang.UnsupportedOperationException",
            ));
        }
        names.push(Some(name.to_owned()));
        if !self.record.filtersWereApplied() {
            order_record_filters(names, &mut self.record_filter_capacity);
        }
        if builder.filter_link.ptr_eq(&Arc::downgrade(&self.filters)) {
            builder.filters.clone_from(&filters);
        }
        Ok(())
    }
}

// CommonInfo.addFilter creates a HashSet for a previously unfiltered site.
// A builder-supplied LinkedHashSet, including an empty one, retains insertion order.
fn order_record_filters(names: &mut [Option<String>], capacity: &mut u32) {
    if *capacity == 0 {
        *capacity = 16;
    }
    if *capacity < (1 << 30) && names.len() * 4 > *capacity as usize * 3 {
        *capacity *= 2;
    }
    names.sort_by_key(|name| {
        let hash = name.as_deref().map_or(0, |s| s.javaHashCode() as u32);
        (hash ^ (hash >> 16)) & (*capacity - 1)
    });
}

/// A short-lived mutable view of a builder's INFO map. Use the borrowed
/// getAttributes() for reads. Changes here publish the updated map to every
/// record that still shares it, with the builder's modifier flags unchanged.
pub struct VariantBuilderAttributes<'a> {
    builder: &'a mut VariantContextBuilder,
}

impl VariantBuilderAttributes<'_> {
    /// Return the previous value or None for an absent entry. A stored
    /// VariantAttribute::Null remains distinguishable from an absent entry.
    pub fn put(
        &mut self,
        key: impl Into<String>,
        value: impl Into<VariantAttribute>,
    ) -> Result<Option<VariantAttribute>, Error> {
        if self.builder.immutable_attributes {
            return Err(Error::without_message(
                "java.lang.UnsupportedOperationException",
            ));
        }
        Ok(self.builder.put_raw(key.into(), value.into()))
    }

    pub fn remove(&mut self, key: &str) -> Option<VariantAttribute> {
        let previous = self.builder.attributes.as_mut()?.remove(key)?;
        self.builder.info_keys.retain(|k| k != key);
        self.builder.publish_attributes();
        Some(previous)
    }

    /// Clear in place. CommonInfo.clearAttributes replaces its map and
    /// therefore has a different effect on aliases.
    pub fn clear(&mut self) {
        if let Some(map) = self.builder.attributes.as_mut() {
            map.clear();
        }
        self.builder.info_keys.clear();
        self.builder.publish_attributes();
    }
}

/// A mutable view of a builder's ordered filter set or a shared record's
/// getFiltersMaybeNull() set. No lock is held between method calls.
pub struct VariantBuilderFilters<'a> {
    builder: &'a mut VariantContextBuilder,
    record: Option<&'a mut SharedVariantContext>,
}

impl VariantBuilderFilters<'_> {
    fn update<T>(&mut self, f: impl FnOnce(&mut Vec<Option<String>>) -> T) -> T {
        if let Some(record) = self.record.as_deref_mut() {
            let mut filters = locked(&record.filters);
            let names = filters
                .as_mut()
                .expect("filter view requires an applied set");
            let result = f(names);
            if !record.record.filtersWereApplied() {
                order_record_filters(names, &mut record.record_filter_capacity);
            }
            if self
                .builder
                .filter_link
                .ptr_eq(&Arc::downgrade(&record.filters))
            {
                self.builder.filters.clone_from(&filters);
            }
            result
        } else {
            let result = f(self
                .builder
                .filters
                .as_mut()
                .expect("filter view requires an applied set"));
            if let Some(link) = self.builder.filter_link.upgrade() {
                locked(&link).clone_from(&self.builder.filters);
            }
            result
        }
    }

    pub fn add<'a>(&mut self, name: impl Into<Option<&'a str>>) -> Result<bool, Error> {
        if self
            .record
            .as_deref()
            .map_or(self.builder.immutable_pass, |record| record.immutable_pass)
        {
            return Err(Error::without_message(
                "java.lang.UnsupportedOperationException",
            ));
        }
        let value = name.into().map(str::to_owned);
        Ok(self.update(|names| {
            if names.contains(&value) {
                return false;
            }
            names.push(value);
            true
        }))
    }

    pub fn remove<'a>(&mut self, name: impl Into<Option<&'a str>>) -> bool {
        let name = name.into();
        self.update(|names| {
            let Some(index) = names.iter().position(|v| v.as_deref() == name) else {
                return false;
            };
            names.remove(index);
            true
        })
    }

    pub fn clear(&mut self) {
        self.update(Vec::clear);
    }
}
