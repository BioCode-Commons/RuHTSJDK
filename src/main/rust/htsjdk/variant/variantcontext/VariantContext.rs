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

//! Immutable variant sites with reference-first alleles and sample genotypes.
//! CommonInfo supplies the filter, quality, and attribute accessors via Deref.
//! Raw coordinates are retained as i64 for diagnostics. The Locatable interface
//! narrows them to Java int values, including positions at telomeres.
#![allow(non_snake_case, non_upper_case_globals)]
use super::{
    genotype::VariantLikelihoods, Allele, AlleleError, CommonInfo, CommonInfoError, Genotype,
    GenotypeBuilder, GenotypeError, GenotypeLikelihoods, GenotypeLikelihoodsError, GenotypeType,
    GenotypesContext, GenotypesContextError, StructuralVariantType, VariantAttribute as Value,
    VariantAttributes, VariantContextBuilder as Builder, VariantContextUtils,
};
use crate::htsjdk::{
    beta::plugin::HtsRecord,
    samtools::util::{FormatUtil, JavaComparable, Locatable, TupleElement},
    tribble::{util::ParsingUtils, Feature, TribbleException},
    variant::vcf::{
        VCFCompoundHeaderLine, VCFConstants as C, VCFHeader, VCFHeaderLineCount as Count,
        VCFHeaderLineType as FieldType, VCFUtils,
    },
};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    ops::Deref,
    sync::{Arc, OnceLock, RwLock},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantContextError {
    class: String,
    message: Option<String>,
}
use VariantContextError as Error;
impl Error {
    pub(super) fn new(class: &str, msg: impl Into<String>) -> Self {
        Self {
            class: class.to_owned(),
            message: Some(msg.into()),
        }
    }
    pub(super) fn without_message(class: &str) -> Self {
        Self {
            class: class.to_owned(),
            message: None,
        }
    }
    pub(super) fn argument(msg: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", msg)
    }
    pub(super) fn state(msg: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalStateException", msg)
    }
    pub(super) fn null(msg: impl Into<String>) -> Self {
        Self::new("java.lang.NullPointerException", msg)
    }
    pub(super) fn bounds(i: i32, n: usize) -> Self {
        Self::new(
            "java.lang.IndexOutOfBoundsException",
            format!("Index {i} out of bounds for length {n}"),
        )
    }
    fn internal(message: String) -> Self {
        TribbleException::internalCodecException(message).into()
    }
    pub fn className(&self) -> &str {
        &self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.className()))
    }
}
impl std::error::Error for Error {}
impl From<TribbleException> for Error {
    fn from(e: TribbleException) -> Self {
        Self {
            class: e.getClassName().into(),
            message: e.getMessageOption(),
        }
    }
}
impl From<GenotypesContextError> for Error {
    fn from(e: GenotypesContextError) -> Self {
        Self {
            class: e.className().into(),
            message: e.getMessage().map(str::to_owned),
        }
    }
}
impl From<GenotypeLikelihoodsError> for Error {
    fn from(e: GenotypeLikelihoodsError) -> Self {
        Self {
            class: e.className().into(),
            message: e.getMessage(),
        }
    }
}
macro_rules! lift_error {
    ($ty:ty) => {
        impl From<$ty> for Error {
            fn from(e: $ty) -> Self {
                Self::new(e.className(), e.getMessage())
            }
        }
    };
}
lift_error!(GenotypeError);
lift_error!(AlleleError);
lift_error!(CommonInfoError);

macro_rules! variant_enum {
    ($name:ident, $java:literal, $n:literal, $($kind:ident),+)=>{
        #[derive(Debug,Clone,Copy,PartialEq,Eq,PartialOrd,Ord,Hash)]
        #[allow(non_camel_case_types)]
        pub enum $name {$($kind),+}
        impl $name {
            pub const fn values()->[Self;$n]{[$(Self::$kind),+]}
            pub const fn name(self)->&'static str {match self{$(Self::$kind=>stringify!($kind)),+}}
            pub const fn ordinal(self)->i32{self as i32}
            pub fn valueOf(name:&str)->Result<Self,Error>{
                Self::values().into_iter().find(|v|v.name()==name).ok_or_else(||Error::argument(
                    format!("No enum constant htsjdk.variant.variantcontext.VariantContext.{}.{name}",$java)))
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str(self.name())}
        }
    }
}
variant_enum!(
    VariantType,
    "Type",
    6,
    NO_VARIATION,
    SNP,
    MNP,
    INDEL,
    SYMBOLIC,
    MIXED
);
variant_enum!(
    VariantValidation,
    "Validation",
    3,
    ALLELES,
    GENOTYPES,
    FILTERS
);
use VariantType as Type;
use VariantValidation as Check;

// At most one null and one literal "null" can occur in a filter set.
// Keep ordinary records compact and resolve the ambiguity only on that path.
#[derive(Debug, Clone, Copy)]
pub(super) enum NullFilter {
    Absent,
    First,
    Last,
}

#[derive(Debug, Clone)]
pub struct VariantContext {
    common: CommonInfo,
    pub(super) contig: Arc<str>,
    start: i64,
    stop: i64,
    id: String,
    pub(super) alleles: Arc<[Allele]>,
    pub(super) genotypes: Option<Arc<GenotypesContext>>,
    pub(crate) filter_order: Vec<String>,
    pub(super) null_filter: NullFilter,
    pub(super) info_order: Vec<String>,
    pub(crate) table_info: Option<Arc<OnceLock<String>>>,
    fully_decoded: bool,
    types: [OnceLock<Type>; 2],
    genotype_counts: OnceLock<[i32; 6]>,
    monomorphic: OnceLock<bool>,
}
impl Deref for VariantContext {
    type Target = CommonInfo;
    fn deref(&self) -> &Self::Target {
        &self.common
    }
}
impl Locatable for VariantContext {
    fn getContig(&self) -> Option<&str> {
        Some(&self.contig)
    }
    fn getStart(&self) -> i32 {
        self.start as i32
    }
    fn getEnd(&self) -> i32 {
        self.stop as i32
    }
}
impl Feature for VariantContext {}
impl HtsRecord for VariantContext {}
fn list(alleles: &[Allele]) -> String {
    format!("[{}]", ParsingUtils::join(", ", alleles))
}

// A dense VCF record normally owns two copies of every INFO key and
// one scalar per key. Reuse only cleared allocations from a record that
// has finished writing. No decode state, map or ordering is shared.
thread_local! {
    static INFO_TEXT: std::cell::Cell<Option<Vec<String>>> =
        const { std::cell::Cell::new(None) };
}

impl VariantContext {
    pub(crate) fn takeInfoTextBuffers(fields: usize) -> Vec<String> {
        if fields < 32 {
            return Vec::new();
        }
        Self::take_info_buffers()
    }

    pub(crate) fn takeInfoKeyBuffers(fields: usize) -> Vec<String> {
        if !(16..=256).contains(&fields) {
            return Vec::new();
        }
        Self::take_info_buffers()
    }

    fn take_info_buffers() -> Vec<String> {
        INFO_TEXT
            .try_with(|slot| slot.replace(Some(Vec::new())).unwrap_or_default())
            .unwrap_or_default()
    }

    pub(crate) fn recycleInfoText(self) {
        self.recycle_info_storage(true);
    }

    pub(crate) fn recycleInfoKeys(self) {
        self.recycle_info_storage(false);
    }

    fn recycle_info_storage(mut self, include_values: bool) {
        let n = self.info_order.len();
        let minimum = if include_values { 32 } else { 16 };
        if !(minimum..=256).contains(&n)
            || self.info_order.capacity() > 768
            || self.getAttributes().len() != n
        {
            return;
        }
        let _ = INFO_TEXT.try_with(|slot| {
            // Only a decoder on this thread can request storage. A writer
            // with no matching reader releases the site normally.
            let Some(previous) = slot.take() else { return };
            if !previous.is_empty() {
                slot.set(Some(previous));
                return;
            }
            let mut spare = std::mem::take(&mut self.info_order);
            spare.retain_mut(|s| {
                s.clear();
                s.capacity() <= 64
            });
            spare.reserve_exact(if include_values { n * 2 } else { n });
            for (mut key, value) in self.common.take_attributes() {
                if key.capacity() <= 64 {
                    key.clear();
                    spare.push(key);
                }
                if !include_values {
                    continue;
                }
                if let Value::String(mut text) = value {
                    if text.capacity() <= 64 {
                        text.clear();
                        spare.push(text);
                    }
                }
            }
            slot.set(Some(spare));
        });
    }
}

impl VariantContext {
    pub const serialVersionUID: i64 = 1;
    pub const NO_LOG10_PERROR: f64 = CommonInfo::NO_LOG10_PERROR;
    pub const NO_GENOTYPES: &'static GenotypesContext = GenotypesContext::NO_GENOTYPES;
    pub const PASSES_FILTERS: &'static [&'static str] = &[];
    pub const VALID_FILTER: &'static str = "^[!-:<-~]+$";
    const MAX_ALLELE_SIZE_FOR_NON_SV: i32 = 150;
    pub(super) fn build(
        b: &Builder,
        attributes: Option<VariantAttributes>,
        info_order: Vec<String>,
    ) -> Result<Self, Error> {
        Self::build_parts(b, attributes, info_order, b.id.clone(), b.source.clone(), None)
    }

    /// The default table writer may store an immutable rendering of just the
    /// header-declared INFO cells. It never includes coordinates or calls.
    #[doc(hidden)]
    pub fn tableInfoCell(&self) -> Option<&OnceLock<String>> {
        self.table_info.as_deref()
    }

    /// Checked site projection. The codec established two distinct alleles,
    /// checked the reference span and validated any explicit END token.
    /// Preserve CommonInfo validation and a distinct record identity.
    pub(crate) fn projected_columns(
        source: Option<&str>, contig: Arc<str>, position: i32,
        id: &str, quality: f64, alleles: Arc<[Allele]>, genotypes: Option<GenotypesContext>,
        pass: bool, explicit_end: Option<(&str, i32)>, retain_info: bool,
    ) -> Result<Self, Error> {
        let stop = match explicit_end {
            Some((_, end)) => i64::from(end),
            None => i64::from(position) + i64::from(alleles[0].length()) - 1,
        };
        let (attributes, info_order) = if let Some((raw, _)) = explicit_end.filter(|_| retain_info) {
            let mut attrs = VariantAttributes::with_capacity(1);
            attrs.insert(C::END_KEY.to_owned(), Value::String(raw.to_owned()));
            (Some(attrs), vec![C::END_KEY.to_owned()])
        } else {
            (None, Vec::new())
        };
        let common = CommonInfo::new(source.map(str::to_owned), quality, pass.then(HashSet::new), attributes)?;
        Ok(Self {
            common, contig, start: i64::from(position), stop,
            id: id.to_owned(), alleles,
            genotypes: genotypes.map(|calls| {
                calls.freeze();
                Arc::new(calls)
            }),
            filter_order: Vec::new(), null_filter: NullFilter::Absent,
            info_order, table_info: None, fully_decoded: false, types: Default::default(),
            genotype_counts: OnceLock::new(), monomorphic: OnceLock::new(),
        })
    }

    pub(super) fn build_parts(
        b: &Builder,
        attributes: Option<VariantAttributes>,
        info_order: Vec<String>,
        id: Option<String>,
        source: Option<String>,
        owned: Option<Arc<[Allele]>>,
    ) -> Result<Self, Error> {
        let contig = b
            .contig
            .clone()
            .ok_or_else(|| Error::argument("Contig cannot be null"))?;
        let id =
            id.filter(|s| !s.is_empty()).ok_or_else(|| {
                Error::argument("ID field cannot be the null or the empty string")
            })?;
        let (filter_order, null_filter) = Self::collect_filters(b.filters.iter().flatten());
        let filters = b
            .filters
            .as_ref()
            .map(|_| filter_order.iter().cloned().collect());
        let common = CommonInfo::new(source, b.log_error, filters, attributes)?;
        let input = owned.as_deref().or(b.alleles.as_deref())
            .ok_or_else(|| Error::argument("Alleles cannot be null"))?;
        let mut reference_index = None;
        for (i, a) in input.iter().enumerate() {
            if input[..i]
                .iter()
                .any(|prev| a.equalsWithReferenceState(prev, true))
            {
                return Err(Error::argument(format!(
                    "Duplicate allele added to VariantContext: {a}"
                )));
            }
            if a.isReference() {
                if reference_index.is_some() {
                    return Err(Error::argument(format!(
                    "Alleles for a VariantContext must contain at most one reference allele: {}",list(input))));
                }
                reference_index = Some(i);
            }
        }
        if input.is_empty() {
            return Err(Error::argument(
                "Cannot create a VariantContext with an empty allele list",
            ));
        }
        if reference_index.is_none() {
            return Err(Error::argument(format!(
                "Alleles for a VariantContext must contain at least one reference allele: {}",
                list(input)
            )));
        }
        let reference_index = reference_index.unwrap();
        let mut alleles = match owned {
            Some(v) => v,
            None => Arc::clone(b.alleles.as_ref().unwrap()),
        };
        if reference_index != 0 {
            Arc::make_mut(&mut alleles)[..=reference_index].rotate_right(1);
        }
        // HTSJDK freezes the original context after checking the ID and
        // alleles, before validating the completed record.
        if let Some(genotypes) = &b.genotypes {
            genotypes.freeze();
        }
        let vc = Self {
            common,
            contig,
            start: b.start,
            stop: b.stop,
            id,
            alleles,
            genotypes: b.genotypes.clone(),
            filter_order,
            null_filter,
            info_order,
            table_info: None,
            fully_decoded: b.fully_decoded,
            types: Default::default(),
            genotype_counts: OnceLock::new(),
            monomorphic: OnceLock::new(),
        };
        if b.checks.contains(&true) {
            vc.validateStop()?;
        }
        if b.checks[Check::ALLELES as usize] && vc.alleles.iter().any(Allele::isNoCall) {
            return Err(Error::argument(format!(
                "BUG: Cannot add a no call allele to a variant context {} vc={}",
                list(&vc.alleles),
                vc.toString()?
            )));
        }
        if b.checks[Check::GENOTYPES as usize] {
            vc.validate_genotypes()?;
        }
        if b.checks[Check::FILTERS as usize] {
            for filter in b.filters.iter().flatten() {
                let s = filter
                    .as_ref()
                    .ok_or_else(|| Error::state("'null' is not a valid filter string."))?;
                Self::validate_filter(s)?;
            }
        }
        Ok(vc)
    }
    fn validate_genotypes(&self) -> Result<(), Error> {
        for g in self.getGenotypes().iterator()? {
            // UNAVAILABLE means zero alleles. Its loop is already empty,
            // so there is no need to compute and cache a genotype type.
            for a in g.getAlleles() {
                if a.isCalled() && !self.hasAllele(a) {
                    return Err(Error::state(format!(
                        "Allele in genotype {a} not in the variant context {}",
                        list(&self.alleles)
                    )));
                }
            }
        }
        Ok(())
    }
    fn validate_filter(s: &str) -> Result<(), Error> {
        if s.is_empty() || !s.bytes().all(|b| matches!(b,b'!'..=b':'|b'<'..=b'~')) {
            return Err(Error::state(format!(
                "Filter '{s}' contains an illegal character. It must conform to the regex ;'{}",
                Self::VALID_FILTER
            )));
        }
        Ok(())
    }

    /// Consuming equivalent of fromVariant(...).genotypes(...).makeOwned().
    /// The original constructor already checked and ordered these same
    /// immutable alleles. No sample-dependent cache survives the replacement.
    pub fn withGenotypesOwned(mut self, genotypes: GenotypesContext) -> Result<Self, Error> {
        self.start = i64::from(self.getStart());
        self.stop = i64::from(self.getEnd());
        self.common = self.common.into_new_record()?;
        Builder::order_copied_keys(&mut self.info_order);
        genotypes.freeze();
        self.genotypes = Some(Arc::new(genotypes));
        self.genotype_counts = OnceLock::new();
        self.monomorphic = OnceLock::new();
        self.validateStop()?;
        self.validate_genotypes()?;
        if self.filtersWereApplied() {
            for filter in self.filter_values() {
                let name =
                    filter.ok_or_else(|| Error::state("'null' is not a valid filter string."))?;
                Self::validate_filter(name)?;
            }
        }
        Ok(self)
    }
    /// Equivalent to a builder copying the current record, optionally
    /// replacing genotypes and setting its filters. Keep the existing INFO
    /// values and alleles without cloning those maps for every record.
    /// None denotes an unapplied filter, Some(empty) denotes PASS.
    pub fn withFiltersOwned(
        mut self,
        filters: Option<Vec<String>>,
        genotypes: Option<GenotypesContext>,
    ) -> Result<Self, Error> {
        let check = self.filtersWereApplied() || filters.is_some();
        self.filter_order.clear();
        self.null_filter = NullFilter::Absent;
        let applied = filters.map(|names| {
            let mut unique = HashSet::with_capacity(names.len());
            for name in names {
                if unique.insert(name.clone()) { self.filter_order.push(name); }
            }
            unique
        });
        self.common.replace_filters(applied);
        if let Some(genotypes) = genotypes {
            return self.withGenotypesOwned(genotypes);
        }
        self.start = i64::from(self.getStart());
        self.stop = i64::from(self.getEnd());
        self.common = self.common.into_new_record()?;
        Builder::order_copied_keys(&mut self.info_order);
        if check {
            self.validateStop()?;
            for filter in &self.filter_order {
                Self::validate_filter(filter)?;
            }
        }
        Ok(self)
    }

    fn validateStop(&self) -> Result<(), Error> {
        if self.hasAttribute(C::END_KEY) {
            let end = self.getAttributeAsInt(C::END_KEY, -1)?;
            if end != self.getEnd() {
                return Err(TribbleException::new(format!(
                    "Badly formed variant context at location {}:{}; getEnd() was {} but this VariantContext contains an END key with value {end}",
                    self.contig,self.getStart(),self.getEnd())).into());
            }
        } else {
            let n = self.stop.wrapping_sub(self.start).wrapping_add(1);
            if !self.hasSymbolicAlleles() && n != i64::from(self.getReference().length()) {
                return Err(Error::state(format!(
                    "BUG: GenomeLoc {}:{}-{} has a size == {n} but the variation reference allele has length {} this = {}",
                    self.contig,self.start,self.stop,self.getReference().length(),self.toString()?)));
            }
        }
        Ok(())
    }
    pub fn getCommonInfo(&self) -> &CommonInfo {
        &self.common
    }
    /// The order seen by HTSJDK callers iterating getAttributes().entrySet().
    pub fn attributeKeysInIterationOrder(&self) -> &[String] {
        &self.info_order
    }
    pub(super) fn collect_filters<'a>(
        names: impl Iterator<Item = &'a Option<String>>,
    ) -> (Vec<String>, NullFilter) {
        let mut null = NullFilter::Absent;
        let mut ordered = Vec::with_capacity(names.size_hint().0);
        for name in names {
            if let Some(name) = name {
                ordered.push(name.clone());
            } else {
                null = if ordered.iter().any(|s| s == "null") {
                    NullFilter::Last
                } else {
                    NullFilter::First
                };
                ordered.push("null".to_owned());
            }
        }
        (ordered, null)
    }
    pub(crate) fn filter_values(&self) -> impl Iterator<Item = Option<&str>> {
        let null = match self.null_filter {
            NullFilter::Absent => None,
            NullFilter::First => self.filter_order.iter().position(|s| s == "null"),
            NullFilter::Last => self.filter_order.iter().rposition(|s| s == "null"),
        };
        self.filter_order
            .iter()
            .enumerate()
            .map(move |(i, name)| (Some(i) != null).then_some(name.as_str()))
    }
    /// Applied filters in the reader's order, before VCFEncoder sorting.
    pub fn filtersInIterationOrder(&self) -> &[String] {
        &self.filter_order
    }
    // Only the shared builder adapter mutates a private snapshot.
    pub(super) fn mutable_common_info(&mut self) -> &mut CommonInfo {
        &mut self.common
    }
    pub fn getSource(&self) -> Option<&str> {
        self.common.getName()
    }
    pub fn hasID(&self) -> bool {
        self.id != C::EMPTY_ID_FIELD
    }
    pub fn emptyID(&self) -> bool {
        !self.hasID()
    }
    pub fn getID(&self) -> &str {
        &self.id
    }
    pub fn getContig(&self) -> &str {
        &self.contig
    }
    pub fn getStart(&self) -> i32 {
        self.start as i32
    }
    pub fn getEnd(&self) -> i32 {
        self.stop as i32
    }
    pub fn isFullyDecoded(&self) -> bool {
        self.fully_decoded
    }
    pub fn getReference(&self) -> &Allele {
        &self.alleles[0]
    }
    pub fn getAlleles(&self) -> &[Allele] {
        &self.alleles
    }
    pub fn getAlternateAlleles(&self) -> &[Allele] {
        &self.alleles[1..]
    }
    pub fn isBiallelic(&self) -> bool {
        self.alleles.len() == 2
    }
    pub fn getNAlleles(&self) -> i32 {
        self.alleles.len() as i32
    }
    pub fn getAllele(&self, bases: impl AsRef<[u8]>) -> Option<&Allele> {
        static NO_CALL: Allele = Allele::NO_CALL;
        let bases = bases.as_ref();
        if NO_CALL.basesMatch(bases) {
            return Some(&NO_CALL);
        }
        self.alleles.iter().find(|a| a.basesMatch(bases))
    }
    pub fn getAlternateAllele(&self, i: i32) -> Result<&Allele, Error> {
        let index = i.wrapping_add(1);
        self.alleles
            .get(index as usize)
            .ok_or_else(|| Error::bounds(index, self.alleles.len()))
    }
    pub fn hasAllele(&self, a: &Allele) -> bool {
        self.hasAlleleWithReferenceState(a, false)
    }
    pub fn hasAlleleWithReferenceState(&self, a: &Allele, ignoreRefState: bool) -> bool {
        self.alleles
            .iter()
            .any(|b| b.equalsWithReferenceState(a, ignoreRefState))
    }
    pub fn hasAlternateAllele(&self, a: &Allele) -> bool {
        self.hasAlternateAlleleWithReferenceState(a, false)
    }
    pub fn hasAlternateAlleleWithReferenceState(&self, a: &Allele, ignoreRefState: bool) -> bool {
        self.getAlternateAlleles()
            .iter()
            .any(|b| b.equalsWithReferenceState(a, ignoreRefState))
    }
    pub fn hasSameAllelesAs(&self, other: &Self) -> bool {
        self.getReference() == other.getReference() && self.hasSameAlternateAllelesAs(other)
    }
    pub fn hasSameAlternateAllelesAs(&self, other: &Self) -> bool {
        self.alleles.len() == other.alleles.len()
            && self
                .getAlternateAlleles()
                .iter()
                .all(|a| other.hasAlternateAllele(a))
    }
    pub fn getAlleleIndex(&self, a: &Allele) -> i32 {
        self.alleles
            .iter()
            .position(|x| x == a)
            .map_or(-1, |i| i as i32)
    }
    pub fn getAlleleIndices(&self, alleles: &[Allele]) -> Vec<i32> {
        alleles.iter().map(|a| self.getAlleleIndex(a)).collect()
    }
    #[deprecated(note = "Use getGLIndicesOfAlternateAllele")]
    pub fn getGLIndecesOfAlternateAllele(&self, a: &Allele) -> Result<[i32; 3], Error> {
        self.getGLIndicesOfAlternateAllele(a)
    }
    pub fn getGLIndicesOfAlternateAllele(&self, target: &Allele) -> Result<[i32; 3], Error> {
        let i = self.getAlleleIndex(target);
        if i == -1 {
            return Err(Error::argument(format!(
                "Allele {target} not in this VariantContex {}",
                self.toString()?
            )));
        }
        Ok(GenotypeLikelihoods::getPLIndicesOfAlleles(0, i))
    }
    pub fn getType(&self) -> Type {
        self.getTypeIgnoringNonRef(false)
    }
    pub fn getTypeIgnoringNonRef(&self, ignoreNonRef: bool) -> Type {
        *self.types[usize::from(ignoreNonRef)].get_or_init(|| {
            let ref_len = self.getReference().length();
            let mut ty = None;
            for a in self.getAlternateAlleles() {
                if ignoreNonRef && a.isNonRefAllele() {
                    continue;
                }
                let next = if a.isSymbolic() {
                    Type::SYMBOLIC
                } else if a.length() != ref_len {
                    Type::INDEL
                } else if ref_len == 1 {
                    Type::SNP
                } else {
                    Type::MNP
                };
                if ty.is_some_and(|v| v != next) {
                    return Type::MIXED;
                }
                ty = Some(next);
            }
            ty.unwrap_or(Type::NO_VARIATION)
        })
    }
    pub fn isSNP(&self) -> bool {
        self.getType() == Type::SNP
    }
    pub fn isVariant(&self) -> bool {
        self.getType() != Type::NO_VARIATION
    }
    pub fn isPointEvent(&self) -> bool {
        self.isSNP() || !self.isVariant()
    }
    pub fn isIndel(&self) -> bool {
        self.getType() == Type::INDEL
    }
    pub fn isSimpleInsertion(&self) -> bool {
        self.isSimpleIndel() && self.getReference().length() == 1
    }
    pub fn isSimpleDeletion(&self) -> bool {
        self.isSimpleIndel() && self.alleles[1].length() == 1
    }
    pub fn isSimpleIndel(&self) -> bool {
        if !self.isIndel() || !self.isBiallelic() {
            return false;
        }
        let r = self.getReference().getBases();
        let a = self.alleles[1].getBases();
        !r.is_empty() && !a.is_empty() && r[0] == a[0] && (r.len() == 1 || a.len() == 1)
    }
    pub fn isComplexIndel(&self) -> bool {
        self.isIndel() && !self.isSimpleIndel()
    }
    pub fn isSymbolic(&self) -> bool {
        self.getType() == Type::SYMBOLIC
    }
    pub fn isStructuralIndel(&self) -> bool {
        // The upstream test is signed, so long deletions do not qualify.
        self.isIndel()
            && self.getAlternateAlleles().iter().any(|a| {
                a.length().wrapping_sub(self.getReference().length())
                    > Self::MAX_ALLELE_SIZE_FOR_NON_SV
            })
    }
    pub fn isSymbolicOrSV(&self) -> bool {
        self.isSymbolic() || self.isStructuralIndel()
    }
    pub fn isMNP(&self) -> bool {
        self.getType() == Type::MNP
    }
    pub fn isMixed(&self) -> bool {
        self.getType() == Type::MIXED
    }
    pub fn getIndelLengths(&self) -> Option<Vec<i32>> {
        (self.isIndel() || self.isMixed()).then(|| {
            self.getAlternateAlleles()
                .iter()
                .map(|a| a.length().wrapping_sub(self.getReference().length()))
                .collect()
        })
    }
    pub fn isReferenceBlock(&self) -> bool {
        self.isBiallelic()
            && self.alleles[1].isNonRefAllele()
            && !matches!(self.getAttribute(C::END_KEY), None | Some(Value::Null))
    }
    pub fn hasSymbolicAlleles(&self) -> bool {
        Self::hasSymbolicAllelesIn(&self.alleles)
    }
    pub fn hasSymbolicAllelesIn(alleles: &[Allele]) -> bool {
        alleles.iter().any(Allele::isSymbolic)
    }
    pub fn getStructuralVariantType(&self) -> Result<Option<StructuralVariantType>, Error> {
        self.getAttributeAsString(C::SVTYPE, None)
            .map(|v| StructuralVariantType::valueOf(&v).map_err(Error::argument))
            .transpose()
    }
    pub fn getNSamples(&self) -> i32 {
        self.getGenotypes().size()
    }
    pub fn hasGenotypes(&self) -> bool {
        !self.getGenotypes().isEmpty()
    }
    pub fn hasGenotypesForSamples(
        &self,
        samples: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<bool, Error> {
        Ok(self.getGenotypes().containsSamples(samples)?)
    }
    pub fn getGenotypes(&self) -> &GenotypesContext {
        self.genotypes.as_deref().unwrap_or(Self::NO_GENOTYPES)
    }
    /// Inspect the lazy payload only when no other record can observe
    /// whether this genotype collection is decoded. Leave the parser and
    /// its caches untouched, including when the caller declines the input.
    #[doc(hidden)]
    pub fn getUnsharedUnparsedGenotypeData<D: Send + Sync + 'static>(&mut self) -> Option<Arc<D>> {
        Arc::get_mut(self.genotypes.as_mut()?)?.getUnparsedGenotypeData::<D>()
    }
    pub fn getGenotypesOrderedByName(
        &self,
    ) -> Result<impl ExactSizeIterator<Item = &Arc<Genotype>>, Error> {
        Ok(self.getGenotypes().iterateInSampleNameOrder()?)
    }
    pub fn getGenotypesOrderedBy(
        &self,
        order: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<Vec<Option<&Arc<Genotype>>>, Error> {
        Ok(self.getGenotypes().iterateInExplicitOrder(order)?)
    }
    pub fn getGenotypesForSample(&self, sample: &str) -> Result<GenotypesContext, Error> {
        self.getGenotypesForSamples([sample])
    }
    pub fn getGenotypesForSamples(
        &self,
        names: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<GenotypesContext, Error> {
        Ok(self.getGenotypes().subsetToSamples(names)?)
    }
    pub fn getSampleNames(&self) -> Result<HashSet<Option<&str>>, Error> {
        Ok(self.getGenotypes().getSampleNames()?)
    }
    pub fn getSampleNamesOrderedByName(&self) -> Result<&[Option<String>], Error> {
        Ok(self.getGenotypes().getSampleNamesOrderedByName()?)
    }
    pub fn getGenotype<'a>(
        &self,
        sample: impl Into<Option<&'a str>>,
    ) -> Result<Option<&Arc<Genotype>>, Error> {
        Ok(self.getGenotypes().getBySample(sample)?)
    }
    pub fn hasGenotype<'a>(&self, sample: impl Into<Option<&'a str>>) -> Result<bool, Error> {
        Ok(self.getGenotypes().containsSample(sample)?)
    }
    pub fn getGenotypeByIndex(&self, i: i32) -> Result<Option<&Arc<Genotype>>, Error> {
        if i >= self.getNSamples() {
            return Ok(None);
        }
        Ok(Some(self.getGenotypes().get(i)?))
    }
    pub fn getMaxPloidy(&self, defaultPloidy: i32) -> Result<i32, Error> {
        Ok(self.getGenotypes().getMaxPloidy(defaultPloidy)?)
    }
    pub fn calcVCFGenotypeKeys(&self, header: &VCFHeader) -> Result<Vec<String>, Error> {
        // Only key names are needed. Snapshotting every map also cloned
        // all extended strings and arrays merely to discard their values.
        let mut keys = HashSet::new();
        let (mut saw_gt, mut gq, mut dp, mut ad, mut pl, mut ft) = (false, false, false, false, false, false);
        for g in self.getGenotypes().iterator()? {
            g.withExtendedAttributes(|fields| {
                for key in fields.keys() {
                    if !keys.contains(key) {
                        keys.insert(key.clone());
                    }
                }
            });
            saw_gt |= g.isAvailable();
            gq |= g.hasGQ();
            dp |= g.hasDP();
            ad |= g.hasAD();
            pl |= g.hasPL();
            ft |= g.isFiltered();
        }
        // The five standard keys are already in Java String order.
        // If no extended attributes are present we can emit them without
        // hashing them, sorting the result, or shifting it to prepend GT.
        let standard = [
            (ad, C::GENOTYPE_ALLELE_DEPTHS),
            (dp, C::DEPTH_KEY),
            (ft, C::GENOTYPE_FILTER_KEY),
            (gq, C::GENOTYPE_QUALITY_KEY),
            (pl, C::GENOTYPE_PL_KEY),
        ];
        if keys.is_empty() {
            let count = standard.iter().filter(|(present, _)| *present).count();
            let gt = saw_gt || (count == 0 && header.hasGenotypingData());
            let mut sorted = Vec::with_capacity(count + usize::from(gt));
            if gt {
                sorted.push(C::GENOTYPE_KEY.to_owned());
            }
            for (present, key) in standard {
                if present {
                    sorted.push(key.to_owned());
                }
            }
            return Ok(sorted);
        }
        for (present, key) in standard {
            if present {
                keys.insert(key.to_owned());
            }
        }
        let mut sorted: Vec<_> = keys.into_iter().collect();
        sorted.sort_by(|a, b| a.javaCompareTo(b).cmp(&0));
        if saw_gt || (sorted.is_empty() && header.hasGenotypingData()) {
            sorted.insert(0, C::GENOTYPE_KEY.to_owned());
        }
        Ok(sorted)
    }
    pub fn subContextFromSample(&self, sample: &str) -> Result<Self, Error> {
        self.subContextFromSamples([sample])
    }
    pub fn subContextFromSamples(
        &self,
        samples: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<Self, Error> {
        self.subContextFromSamplesWithAlleles(samples, true)
    }
    /// The subset preserves the sample-set iteration order and the original
    /// allele order. The reference is retained even when absent from every GT.
    pub fn subContextFromSamplesWithAlleles(
        &self,
        samples: impl IntoIterator<Item = impl AsRef<str>>,
        rederiveAllelesFromGenotypes: bool,
    ) -> Result<Self, Error> {
        let names: Vec<_> = samples.into_iter().collect();
        let selected: HashSet<&str> = names.iter().map(AsRef::as_ref).collect();
        if !rederiveAllelesFromGenotypes
            && self
                .getSampleNames()?
                .iter()
                .all(|name| name.is_some_and(|s| selected.contains(s)))
        {
            return Ok(self.clone());
        }
        let subset = self.getGenotypesForSamples(names)?;
        let alleles = if rederiveAllelesFromGenotypes {
            let mut observed = HashSet::new();
            observed.insert(self.getReference().key());
            for g in subset.iterator()? {
                observed.extend(
                    g.getAlleles()
                        .iter()
                        .filter(|a| a.isCalled())
                        .map(Allele::key),
                );
            }
            self.alleles
                .iter()
                .filter(|a| observed.contains(&a.key()))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            self.alleles.to_vec()
        };
        Builder::fromVariant(self)
            .alleles(alleles)
            .genotypes(subset)
            .make()
    }
    pub fn getCalledChrCount(&self) -> Result<i32, Error> {
        self.called_count(None, self.getGenotypes())
    }
    pub fn getCalledChrCountForAllele(&self, a: &Allele) -> Result<i32, Error> {
        self.called_count(Some(a), self.getGenotypes())
    }
    pub fn getCalledChrCountForSamples(
        &self,
        samples: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<i32, Error> {
        self.getCalledChrCountForAlleleAndSamples(None, samples)
    }
    pub fn getCalledChrCountForAlleleAndSamples<'a>(
        &self,
        allele: impl Into<Option<&'a Allele>>,
        samples: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<i32, Error> {
        let mut names = samples.into_iter().peekable();
        if names.peek().is_none() {
            self.called_count(allele.into(), self.getGenotypes())
        } else {
            self.called_count(allele.into(), &self.getGenotypesForSamples(names)?)
        }
    }
    fn called_count(&self, allele: Option<&Allele>, gs: &GenotypesContext) -> Result<i32, Error> {
        let mut n = 0i32;
        for g in gs.iterator()?.filter(|g| !g.isFiltered()) {
            let count = match allele {
                Some(a) => g.countAllele(a),
                None => g.getAlleles().iter().filter(|a| a.isCalled()).count() as i32,
            };
            n = n.wrapping_add(count);
        }
        Ok(n)
    }
    pub fn isMonomorphicInSamples(&self) -> Result<bool, Error> {
        if let Some(&v) = self.monomorphic.get() {
            return Ok(v);
        }
        let mono = !self.isVariant()
            || (self.hasGenotypes()
                && self.getCalledChrCountForAllele(self.getReference())?
                    == self.getCalledChrCount()?);
        Ok(*self.monomorphic.get_or_init(|| mono))
    }
    pub fn isPolymorphicInSamples(&self) -> Result<bool, Error> {
        Ok(!self.isMonomorphicInSamples()?)
    }
    fn genotype_count(&self, kind: GenotypeType) -> Result<i32, Error> {
        let counts = super::genotypes_context::cache_before_decode(&self.genotype_counts, || {
            let mut counts = [0i32; 6];
            for g in self.getGenotypes().iterator()? {
                let value = &mut counts[g.getType() as usize];
                *value = value.wrapping_add(1);
            }
            Ok(counts)
        })?;
        Ok(counts[kind as usize])
    }
    pub fn getNoCallCount(&self) -> Result<i32, Error> {
        self.genotype_count(GenotypeType::NO_CALL)
    }
    pub fn getHomRefCount(&self) -> Result<i32, Error> {
        self.genotype_count(GenotypeType::HOM_REF)
    }
    pub fn getHetCount(&self) -> Result<i32, Error> {
        self.genotype_count(GenotypeType::HET)
    }
    pub fn getHomVarCount(&self) -> Result<i32, Error> {
        self.genotype_count(GenotypeType::HOM_VAR)
    }
    pub fn getMixedCount(&self) -> Result<i32, Error> {
        self.genotype_count(GenotypeType::MIXED)
    }
    pub fn getAltAlleleWithHighestAlleleCount(&self) -> Result<Option<&Allele>, Error> {
        if self.isBiallelic() {
            return Ok(self.alleles.get(1));
        }
        let mut best = None;
        let mut maximum = i32::MIN;
        for a in self.getAlternateAlleles() {
            let count = self.getCalledChrCountForAllele(a)?;
            if count > maximum {
                maximum = count;
                best = Some(a);
            }
        }
        Ok(best)
    }
    pub fn extraStrictValidation(
        &self,
        reportedReference: Option<&Allele>,
        observedReference: &Allele,
        rsIDs: Option<&HashSet<String>>,
    ) -> Result<(), Error> {
        self.validateReferenceBases(reportedReference, observedReference)?;
        self.validateRSIDs(rsIDs)?;
        self.validateAlternateAlleles()?;
        self.validateChromosomeCounts()
    }
    pub fn validateReferenceBases(
        &self,
        reportedReference: Option<&Allele>,
        observedReference: &Allele,
    ) -> Result<(), Error> {
        if let Some(reported) = reportedReference.filter(|r| !r.basesMatchAllele(observedReference))
        {
            return Err(Error::internal(format!(
                "the REF allele is incorrect for the record at position {}:{}, fasta says {} vs. VCF says {}",
                self.contig,self.getStart(),observedReference.getBaseString(),reported.getBaseString())));
        }
        Ok(())
    }
    pub fn validateRSIDs(&self, rsIDs: Option<&HashSet<String>>) -> Result<(), Error> {
        if let Some(valid) = rsIDs.filter(|_| self.hasID()) {
            for id in self.id.split(C::ID_FIELD_SEPARATOR) {
                if id.starts_with("rs") && !valid.contains(id) {
                    return Err(Error::internal(format!(
                        "the rsID {id} for the record at position {}:{} is not in dbSNP",
                        self.contig,
                        self.getStart()
                    )));
                }
            }
        }
        Ok(())
    }
    pub fn validateAlternateAlleles(&self) -> Result<(), Error> {
        if !self.hasGenotypes() {
            return Ok(());
        }
        let expected: HashSet<_> = self
            .alleles
            .iter()
            .filter(|a| !a.isSymbolic())
            .map(Allele::key)
            .collect();
        let mut observed = HashSet::from([self.getReference().key()]);
        for g in self.getGenotypes().iterator()?.filter(|g| g.isCalled()) {
            observed.extend(
                g.getAlleles()
                    .iter()
                    .filter(|a| a.isCalled() && !a.isSymbolic())
                    .map(Allele::key),
            );
        }
        if expected != observed {
            return Err(Error::internal(format!(
                "one or more of the ALT allele(s) for the record at position {}:{} are not observed at all in the sample genotypes",
                self.contig,self.getStart())));
        }
        Ok(())
    }
    pub fn validateChromosomeCounts(&self) -> Result<(), Error> {
        let n = self.getAlternateAlleles().len().max(1);
        for key in [C::ALLELE_COUNT_KEY, C::ALLELE_FREQUENCY_KEY] {
            let actual = self.getAttributeAsList(key).len();
            if actual != 0 && actual != n {
                return Err(Error::internal(format!(
                    "the {key} tag has the incorrect number of records at position {}:{}, {actual} vs. {n}",self.contig,self.getStart())));
            }
        }
        if !self.hasGenotypes() {
            return Ok(());
        }
        let integer = |v: &Value| {
            FormatUtil::new()
                .parseInt(&v.to_string())
                .map_err(|e| Error::new("java.lang.NumberFormatException", e))
        };
        if let Some(an) = self.getAttribute(C::ALLELE_NUMBER_KEY) {
            if matches!(an, Value::Null) {
                return Err(Error::null("Cannot invoke \"Object.toString()\" because the return value of \"htsjdk.variant.variantcontext.VariantContext.getAttribute(String)\" is null"));
            }
            let reported = integer(an)?;
            let observed = self.getCalledChrCount()?;
            if reported != observed {
                return Err(Error::internal(format!(
                "the Allele Number (AN) tag is incorrect for the record at position {}:{}, {reported} vs. {observed}",self.contig,self.getStart())));
            }
        }
        if self.hasAttribute(C::ALLELE_COUNT_KEY) {
            let acs = self.getAttributeAsList(C::ALLELE_COUNT_KEY);
            for i in 0..n {
                let observed = match self.getAlternateAlleles().get(i) {
                    Some(a) => self.getCalledChrCountForAllele(a)?,
                    None => 0,
                };
                let value = acs
                    .get(i)
                    .ok_or_else(|| Error::bounds(i as i32, acs.len()))?;
                if matches!(value, Value::Null) {
                    return Err(Error::null("Cannot invoke \"Object.toString()\" because the return value of \"java.util.List.get(int)\" is null"));
                }
                let reported = integer(value)?;
                if reported != observed {
                    return Err(Error::internal(format!(
                    "the Allele Count (AC) tag is incorrect for the record at position {}:{}, {reported} vs. {observed}",self.contig,self.getStart())));
                }
            }
        }
        Ok(())
    }
    /// Decode strings according to the header. The leniency switch only
    /// relaxes INFO cardinalities. Genotype attributes always use lenient
    /// cardinality checks, and FT is handled separately from extended fields.
    pub fn fullyDecode(&self, header: &VCFHeader, lenientDecoding: bool) -> Result<Self, Error> {
        self.fully_decode(header, lenientDecoding, None)
    }
    fn fully_decode(
        &self,
        header: &VCFHeader,
        lenient: bool,
        arrays: Option<&HashMap<String, VariantBoxedArray>>,
    ) -> Result<Self, Error> {
        if self.isFullyDecoded() {
            return Ok(self.clone());
        }
        let mut builder = Builder::fromVariant(self);
        let info = self.decode_attributes(self.getAttributes(), header, lenient, arrays)?;
        let keys = self
            .info_order
            .iter()
            .filter(|k| info.contains_key(*k))
            .cloned()
            .collect();
        builder.decoded_attributes(info, keys, 10);
        let calls = self.getGenotypes().iterator()?;
        let mut genotypes = Vec::with_capacity(calls.len());
        for g in calls {
            // An absent map has no shared state and no extended fields to
            // decode. For a present map keep both snapshots and merge order.
            let call = if g.attributes.is_none() {
                GenotypeBuilder::fromGenotypeWithAttributes(g, VariantAttributes::new())
            } else {
                let decoded = self.decode_attributes(&g.getExtendedAttributes(), header, true, None)?;
                let mut call = GenotypeBuilder::fromGenotype(g);
                call.attributes(&decoded)?;
                call
            };
            genotypes.push(Arc::new(call.into_genotype()));
        }
        builder
            .genotypesNoValidation(GenotypesContext::fromGenotypes(genotypes))
            .fullyDecoded(true)
            .make()
    }
    fn decode_attributes(
        &self,
        attributes: &VariantAttributes,
        header: &VCFHeader,
        lenient: bool,
        arrays: Option<&HashMap<String, VariantBoxedArray>>,
    ) -> Result<VariantAttributes, Error> {
        let mut result = VariantAttributes::with_capacity(attributes.len());
        // INFO has a retained source order. Genotype maps without ordering
        // metadata use a deterministic UTF-16 tie breaker within buckets.
        let capacity = (attributes.len().saturating_mul(4) / 3 + 1)
            .next_power_of_two()
            .max(16);
        let bucket = |s: &str| {
            let hash = s.javaHashCode() as u32;
            ((hash ^ (hash >> 16)) as usize) & (capacity - 1)
        };
        let fields: Vec<_> = if std::ptr::eq(attributes, self.getAttributes()) {
            self.info_order
                .iter()
                .map(|key| (key, &attributes[key]))
                .collect()
        } else {
            let mut fields: Vec<_> = attributes.iter().collect();
            fields.sort_by(|(a, _), (b, _)| {
                bucket(a)
                    .cmp(&bucket(b))
                    .then_with(|| a.javaCompareTo(b).cmp(&0))
            });
            fields
        };
        for (field, value) in fields {
            if field == C::GENOTYPE_FILTER_KEY {
                continue;
            }
            let format = VariantContextUtils::getMetaDataForField(header, field)?;
            let array = arrays.and_then(|fields| fields.get(field));
            // Object arrays pass through unchanged, including String[].
            // The separate view retains identity. Its private record keeps
            // only the element projection required by the ordinary builder.
            let decoded = if let Some(array) = array {
                Value::List(array.toList())
            } else {
                self.decode_value(field, value, format)?
            };
            if !matches!(decoded, Value::Null)
                && !lenient
                && format.getCountType() != Count::UNBOUNDED
                && format.getType() != FieldType::Flag
            {
                // HTSJDK only measures a decoded List. Primitive arrays remain
                // one INFO value even though getAttributeAsList boxes their
                // elements. Do this check before forcing any lazy genotypes.
                let observed = match &decoded {
                    Value::List(xs) if array.is_none() => xs.len(),
                    Value::Alleles(xs) => xs.len(),
                    _ => 1,
                };
                let expected = format.getCountForVariantContext(self)?;
                if observed as i32 != expected {
                    return Err(TribbleException::invalidHeader(&format!(
                        "Discordant field size detected for field {field} at {}:{}.  Field had {observed} values but the header says this should have {expected} values based on header record {format}",
                        self.contig,self.getStart())).into());
                }
            }
            result.insert(field.clone(), decoded);
        }
        Ok(result)
    }
    fn decode_value(
        &self,
        field: &str,
        value: &Value,
        format: &VCFCompoundHeaderLine,
    ) -> Result<Value, Error> {
        match value {
            Value::String(_) | Value::Missing => {
                let s = value.string_cast()?;
                if field == C::GENOTYPE_PL_KEY {
                    return Ok(VariantLikelihoods::fromPLField(s).into());
                }
                if s.contains(',') {
                    let trimmed = s.trim_end_matches(',');
                    if trimmed.is_empty() {
                        return Ok(Value::List(Vec::new()));
                    }
                    let decoded = trimmed
                        .split(',')
                        .map(|part| self.decode_one(field, part, format))
                        .collect::<Result<_, _>>()?;
                    Ok(Value::List(decoded))
                } else {
                    self.decode_one(field, s, format)
                }
            }
            Value::List(xs) if xs.is_empty() => Err(Error::bounds(0, 0)),
            Value::List(xs) if matches!(xs.first(), Some(Value::String(_) | Value::Missing)) => {
                let mut values = Vec::with_capacity(xs.len());
                for x in xs {
                    if matches!(x, Value::Null) {
                        return Err(Error::null(
                            "Cannot invoke \"String.equals(Object)\" because \"string\" is null",
                        ));
                    }
                    values.push(self.decode_one(field, x.string_cast()?, format)?);
                }
                Ok(Value::List(values))
            }
            _ => Ok(value.clone()),
        }
    }
    fn decode_one(
        &self,
        field: &str,
        s: &str,
        format: &VCFCompoundHeaderLine,
    ) -> Result<Value, Error> {
        if s == C::MISSING_VALUE_v4 {
            return Ok(Value::Null);
        }
        let bad_number = || {
            Error::from(TribbleException::new(format!(
                "Could not decode field {field} with value {s} of declared type {}",
                format.getType()
            )))
        };
        match format.getType() {
            FieldType::String | FieldType::Character => Ok(s.into()),
            FieldType::Flag if s == "1" || s.eq_ignore_ascii_case("true") => Ok(true.into()),
            FieldType::Flag => Err(TribbleException::new(format!(
                "VariantContext FLAG fields {field} cannot contain false values as seen at {}:{}",
                self.contig,
                self.getStart()
            ))
            .into()),
            FieldType::Integer => FormatUtil::new()
                .parseInt(s)
                .map(Value::Integer)
                .map_err(|_| bad_number()),
            FieldType::Float => VCFUtils::parseVcfDouble(s)
                .map(Value::Double)
                .map_err(|_| bad_number()),
        }
    }
    fn describe(&self, genotypes: Option<&str>) -> String {
        let mut alleles = self.alleles.to_vec();
        alleles.sort();
        let end = if self.start == self.stop {
            String::new()
        } else {
            format!("-{}", self.stop)
        };
        let quality = if self.hasLog10PError() {
            Self::format_decimal(self.getPhredScaledQual(), 2)
        } else {
            ".".to_owned()
        };
        let gt = genotypes.map(|s| format!(" GT={s}")).unwrap_or_default();
        format!(
            "[VC {} @ {}:{}{end} Q{quality} of type={} alleles={} attr={}{gt} filters={}",
            self.getSource().unwrap_or("null"),
            self.contig,
            self.start,
            self.getType(),
            list(&alleles),
            ParsingUtils::sortedString(self.getAttributes()),
            self.filter_order.join(",")
        )
    }
    /// String-backed lazy genotypes are displayed directly. A BCF payload
    /// retains its class name and an opaque process-local identity as in Java
    /// Object.toString. Neither representation forces genotype decoding.
    pub fn toString(&self) -> Result<String, Error> {
        if self.getGenotypes().isLazyWithData() {
            if let Some(raw) = self.getGenotypes().getUnparsedGenotypeData::<String>() {
                return Ok(self.describe(Some(&raw)));
            }
            if let Some(raw) = self
                .getGenotypes()
                .getUnparsedGenotypeData::<&'static str>()
            {
                return Ok(self.describe(Some(&raw)));
            }
            if let Some(raw) = self
                .getGenotypes()
                .getUnparsedGenotypeData::<crate::htsjdk::variant::bcf2::BCF2LazyData>()
            {
                use std::{collections::hash_map::RandomState, hash::BuildHasher};

                // Hash the shared allocation with a process-private key. Two
                // views of the same payload keep the same suffix, and log
                // messages do not expose the allocation's address.
                static KEY: OnceLock<RandomState> = OnceLock::new();
                let identity = KEY
                    .get_or_init(RandomState::new)
                    .hash_one(Arc::as_ptr(&raw)) as u32;
                let label = format!("htsjdk.variant.bcf2.BCF2Codec$LazyData@{identity:x}");
                return Ok(self.describe(Some(&label)));
            }
            return Err(Error::state(
                "Cannot format a non-text lazy genotype payload without decoding",
            ));
        }
        self.toStringDecodeGenotypes()
    }
    pub fn toStringDecodeGenotypes(&self) -> Result<String, Error> {
        Ok(self.describe(Some(&self.getGenotypes().toString()?)))
    }
    pub fn toStringWithoutGenotypes(&self) -> String {
        self.describe(None)
    }
}
impl fmt::Display for VariantContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.toString() {
            Ok(s) => f.write_str(&s),
            Err(e) => fmt::Display::fmt(&e, f),
        }
    }
}

impl VariantContext {
    // Java Formatter rounds the decimal digits half up. Rust's
    // fixed-point formatting would round the binary value to nearest-even.
    pub(crate) fn format_decimal(value: f64, precision: usize) -> String {
        if !value.is_finite() {
            return Value::Double(value).to_string();
        }
        // Decoded BCF FLOATs are exact widenings. In the integral range
        // the shortest Rust decimal can differ from Java Formatter even
        // before any of the requested fractional digits are considered.
        if precision == 2 && value >= (1u64 << 53) as f64 && f64::from(value as f32) == value {
            return format!("{}.00", Self::legacy_integer(value));
        }
        Self::round_decimal_digits(value.to_string(), precision)
    }

    // HTSJDK on JDK 17 formats widening conversions of very large binary32
    // values with its legacy integer-to-decimal digit choice. An equally
    // round-trippable shortest decimal may change the visible integral suffix.
    fn legacy_integer(value: f64) -> u128 {
        // Exact positive binary32 integer in [2^53, 2^128). Even the
        // largest value leaves room for a carry in this u128 accumulator.
        let n = value as u128;
        let exp = n.ilog2();
        if exp < 63 {
            // Up to signed-long range JDK 17 drops zero, one, or two
            // insignificant digits according to the binary spacing.
            let step = match exp {
                0..=57 => 1,
                58..=60 => 10,
                _ => 100,
            };
            return (n + step / 2) / step * step;
        }
        // Start with fifteen significant digits. Try more until the
        // platform's decimal rounding interval contains a candidate.
        let half = 1u128 << (exp - 53 - u32::from(n.is_power_of_two()));
        let places = n.ilog10();
        let mut step = 10u128.pow(places - 14);
        loop {
            let lower = n / step;
            let rem = n % step;
            let mut low = rem < half;
            let mut high = step - rem <= half;
            // This is the range in which the JDK's signed-long digit loop
            // can observe a carry overflow. Reduce by the shared binary power
            // before comparing the scaled remainder and rounding margin.
            if places <= 25 && (low || high) {
                let unit = 10u128.pow(places);
                let shift = places.min(half.ilog2());
                let den = (unit >> shift) * 10;
                let margin = (den * half / step) as i64;
                let residual = (den * rem / step) as i64;
                low = margin <= 0 || residual < margin;
                high = margin <= 0 || residual.wrapping_add(margin) > den as i64;
            }
            if low || high {
                let up = high && (!low || rem * 2 > step || (rem * 2 == step && lower % 2 == 1));
                return (lower + u128::from(up)) * step;
            }
            step /= 10;
        }
    }

    // Work on the original decimal digits. Converting a normalized
    // coefficient back to f64 can round it across a decimal tie.
    pub(crate) fn format_decimal_digits(text: &str, precision: usize) -> String {
        Self::round_decimal_digits(text.to_owned(), precision)
    }

    // The decimal conversion already owns a byte buffer. Round its ASCII
    // digits in place and preserve the sign, including negative zero.
    fn round_decimal_digits(text: String, precision: usize) -> String {
        let mut digits = text.into_bytes();
        let sign = usize::from(digits.first() == Some(&b'-'));
        let point = digits.iter().position(|&x| x == b'.').unwrap_or_else(|| {
            digits.push(b'.');
            digits.len() - 1
        });
        let end = point + precision + 1;
        let round_up = digits.get(end).is_some_and(|&x| x >= b'5');
        digits.resize(end, b'0');
        if round_up {
            let mut carry = true;
            for digit in digits[sign..].iter_mut().rev() {
                match *digit {
                    b'.' => continue,
                    b'9' => *digit = b'0',
                    _ => {
                        *digit += 1;
                        carry = false;
                        break;
                    }
                }
            }
            if carry {
                digits.insert(sign, b'1');
            }
        }
        String::from_utf8(digits).expect("ASCII digits")
    }
}

impl VCFCompoundHeaderLine {
    /// Java getCount(VariantContext). A Number=G declaration is the only
    /// cardinality that may force genotype decoding.
    pub fn getCountForVariantContext(&self, vc: &VariantContext) -> Result<i32, Error> {
        let n = vc.getNAlleles();
        if self.getCountType() == Count::G {
            return Ok(GenotypeLikelihoods::numLikelihoods(n, vc.getMaxPloidy(2)?)?);
        }
        Ok(self.getCountForSite(n, 0)?)
    }
}

#[derive(Debug, Copy, Clone)]
enum ArrayComponent {
    Integer,
    Double,
    String,
    Object,
}

/// A fixed-size reference array for INFO fields. Cloning a handle preserves
/// both null elements and the identity of its storage. The storage is shared
/// across successful fullyDecode calls, just like the original Java array.
#[derive(Debug, Clone)]
pub struct VariantBoxedArray {
    component: ArrayComponent,
    values: Arc<RwLock<Box<[Value]>>>,
}

impl VariantBoxedArray {
    fn new(component: ArrayComponent, values: Vec<Value>) -> Self {
        Self {
            component,
            values: Arc::new(RwLock::new(values.into_boxed_slice())),
        }
    }

    fn typed<T: Into<Value>>(
        component: ArrayComponent,
        values: impl IntoIterator<Item = Option<T>>,
    ) -> Self {
        Self::new(
            component,
            values
                .into_iter()
                .map(|v| v.map_or(Value::Null, Into::into))
                .collect(),
        )
    }

    pub fn integers(values: impl IntoIterator<Item = Option<i32>>) -> Self {
        Self::typed(ArrayComponent::Integer, values)
    }
    pub fn doubles(values: impl IntoIterator<Item = Option<f64>>) -> Self {
        Self::typed(ArrayComponent::Double, values)
    }
    pub fn strings(values: impl IntoIterator<Item = Option<String>>) -> Self {
        Self::typed(ArrayComponent::String, values)
    }
    pub fn objects(values: impl Into<Vec<Value>>) -> Self {
        Self::new(ArrayComponent::Object, values.into())
    }

    pub fn getClassName(&self) -> &'static str {
        match self.component {
            ArrayComponent::Integer => "[Ljava.lang.Integer;",
            ArrayComponent::Double => "[Ljava.lang.Double;",
            ArrayComponent::String => "[Ljava.lang.String;",
            ArrayComponent::Object => "[Ljava.lang.Object;",
        }
    }
    pub fn sameArray(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.values, &other.values)
    }
    pub fn length(&self) -> usize {
        self.values.read().unwrap_or_else(|e| e.into_inner()).len()
    }
    /// Return an owned snapshot. Use set() to update the array itself.
    pub fn toList(&self) -> Vec<Value> {
        self.values
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .to_vec()
    }
    fn bounds(index: i32, length: usize) -> Error {
        Error::new(
            "java.lang.ArrayIndexOutOfBoundsException",
            format!("Index {index} out of bounds for length {length}"),
        )
    }
    pub fn get(&self, index: i32) -> Result<Value, Error> {
        let items = self.values.read().unwrap_or_else(|e| e.into_inner());
        items
            .get(index as usize)
            .cloned()
            .ok_or_else(|| Self::bounds(index, items.len()))
    }

    pub fn set(&self, index: i32, value: impl Into<Value>) -> Result<(), Error> {
        let value = value.into();
        let mut items = self.values.write().unwrap_or_else(|e| e.into_inner());
        let length = items.len();
        let slot = items
            .get_mut(index as usize)
            .ok_or_else(|| Self::bounds(index, length))?;
        match (self.component, &value) {
            (_, Value::Null)
            | (ArrayComponent::Object, _)
            | (ArrayComponent::Integer, Value::Integer(_))
            | (ArrayComponent::Double, Value::Double(_))
            | (ArrayComponent::String, Value::String(_) | Value::Missing) => {
                *slot = value;
                Ok(())
            }
            _ => Err(Error::new(
                "java.lang.ArrayStoreException",
                match &value {
                    Value::Integers(_) => "[I",
                    Value::Doubles(_) => "[D",
                    _ => value.java_class(),
                },
            )),
        }
    }
}

/// A borrowed INFO value. The ordinary VariantAttribute enum stays exhaustive
/// for existing users. Boxed Java arrays are explicit in this separate view.
#[derive(Debug, Copy, Clone)]
pub enum VariantAttributeView<'a> {
    Value(&'a Value),
    Array(&'a VariantBoxedArray),
}

/// A typed view for Object[], Integer[], Double[] and String[] INFO fields.
/// It does not change genotype fields, primitive arrays or the public
/// VariantAttribute enum. The private record is never exposed as an
/// ordinary VariantContext, since that would lose array identity.
#[derive(Debug, Clone)]
pub struct VariantContextWithBoxedArrays {
    record: VariantContext,
    arrays: HashMap<String, VariantBoxedArray>,
}

impl VariantContext {
    /// Apply boxed INFO fields using the semantics of a builder copy.
    /// Existing keys are replaced in the order supplied by the caller.
    pub fn withBoxedArrays(
        &self,
        fields: impl IntoIterator<Item = (impl Into<String>, VariantBoxedArray)>,
    ) -> Result<VariantContextWithBoxedArrays, Error> {
        let mut builder = Builder::fromVariant(self);
        let mut arrays = HashMap::new();
        for (key, array) in fields {
            let key = key.into();
            builder.attribute(&key, Value::List(array.toList()));
            arrays.insert(key, array);
        }
        // An applied filter set enables stop validation on a builder copy.
        // In that case CommonInfo casts an array-valued END to String before
        // parsing the coordinate, which fails even when the array is empty.
        if let Some(end) = arrays.get(C::END_KEY).filter(|_| self.filtersWereApplied()) {
            let class = end.getClassName();
            return Err(Error::new("java.lang.ClassCastException", format!(
                "class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')"
            )));
        }
        Ok(VariantContextWithBoxedArrays {
            record: builder.make()?,
            arrays,
        })
    }
}

impl VariantContextWithBoxedArrays {
    pub fn isFullyDecoded(&self) -> bool {
        self.record.isFullyDecoded()
    }
    pub fn getGenotypes(&self) -> &GenotypesContext {
        self.record.getGenotypes()
    }
    pub fn getNSamples(&self) -> i32 {
        self.record.getNSamples()
    }
    pub fn hasAttribute(&self, key: &str) -> bool {
        self.record.hasAttribute(key)
    }
    pub fn getAttribute(&self, key: &str) -> Option<VariantAttributeView<'_>> {
        if let Some(array) = self.arrays.get(key) {
            Some(VariantAttributeView::Array(array))
        } else {
            self.record
                .getAttribute(key)
                .map(VariantAttributeView::Value)
        }
    }
    pub fn getAttributes(&self) -> impl Iterator<Item = (&str, VariantAttributeView<'_>)> {
        self.record
            .info_order
            .iter()
            .filter_map(move |key| self.getAttribute(key).map(|v| (key.as_str(), v)))
    }
    pub fn getBoxedAttribute(&self, key: &str) -> Option<&VariantBoxedArray> {
        self.arrays.get(key)
    }
    /// Like the ordinary Rust getter this returns a snapshot. Retain the
    /// array handle for write-through access equivalent to Arrays.asList.
    pub fn getAttributeAsList(&self, key: &str) -> Vec<Value> {
        self.arrays.get(key).map_or_else(
            || self.record.getAttributeAsList(key),
            VariantBoxedArray::toList,
        )
    }
    pub fn fullyDecode(&self, header: &VCFHeader, lenient: bool) -> Result<Self, Error> {
        let record = self
            .record
            .fully_decode(header, lenient, Some(&self.arrays))?;
        let mut arrays = self.arrays.clone();
        arrays.retain(|k, _| record.hasAttribute(k));
        Ok(Self { record, arrays })
    }
}


#[cfg(test)]
mod large_qual_tests {
    use super::VariantContext;

    #[test]
    fn widened_bcf_qual_matches_java_17() {
        for (bits, expected) in [
            (0x5a800001, "18014400656965632.00"),
            (0x5c800001, "288230410511450110.00"),
            (0x5e000001, "2305843284091600900.00"),
            (0x61469054, "228928454002124780000.00"),
            (0x69b7c3dc, "27769793092166616000000000.00"),
            (0x7c800000, "5316911983139663500000000000000000000.00"),
        ] {
            let quality = f64::from(f32::from_bits(bits));
            assert_eq!(VariantContext::format_decimal(quality, 2), expected);
        }
    }
}
