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
    genotype::VariantLikelihoods,
    info_order::{Copying, InfoOrder},
    Allele, AlleleError, CommonInfo, CommonInfoError, Genotype, GenotypeBuilder, GenotypeError,
    GenotypeLikelihoods, GenotypeLikelihoodsError, GenotypeType, GenotypesContext,
    GenotypesContextError, Stored, StructuralVariantType, VariantAttribute as Value,
    VariantAttributes, VariantContextBuilder as Builder, VariantContextUtils,
};
use crate::htsjdk::{
    beta::plugin::HtsRecord,
    samtools::util::{java17_decimal::formatFixed, FormatUtil, JavaComparable, Locatable},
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
    sync::{Arc, LazyLock, OnceLock, RwLock},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantContextError {
    class: &'static str,
    message: Option<String>,
}
use VariantContextError as Error;
impl Error {
    pub(super) fn new(class: &'static str, msg: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(msg.into()),
        }
    }
    pub(super) fn without_message(class: &'static str) -> Self {
        Self {
            class,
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
    pub fn className(&self) -> &'static str {
        self.class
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
            class: e.getClassName(),
            message: e.getMessageOption(),
        }
    }
}
impl From<GenotypesContextError> for Error {
    fn from(e: GenotypesContextError) -> Self {
        Self {
            class: e.className(),
            message: e.getMessage().map(str::to_owned),
        }
    }
}
impl From<GenotypeLikelihoodsError> for Error {
    fn from(e: GenotypeLikelihoodsError) -> Self {
        Self {
            class: e.className(),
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

#[derive(Debug, Clone)]
pub struct VariantContext {
    common: CommonInfo,
    pub(super) contig: Arc<str>,
    start: i64,
    stop: i64,
    pub(super) id: Arc<str>,
    pub(super) alleles: Arc<[Allele]>,
    pub(super) genotypes: Option<Arc<GenotypesContext>>,
    pub(crate) filter_order: Vec<String>,
    pub(super) info_order: InfoOrder,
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
impl Feature for VariantContext {
    fn description(&self) -> String {
        self.to_string()
    }
}
impl HtsRecord for VariantContext {}
impl VariantContext {
    // Equivalence: EQH-VCF-AHEAD
    pub(crate) fn accept_record(&mut self) {
        self.common.assign_identity();
    }

    // Equivalence: EQH-VCF-AHEAD
    /// Another reference to the parts of a record that have their own memory.
    pub(crate) fn keep(&self) -> impl Send + 'static {
        let attributes = self.common.stored_attributes().clone();
        let genotypes = self.genotypes.clone();
        (
            attributes,
            genotypes,
            Arc::clone(&self.alleles),
            Arc::clone(&self.id),
        )
    }
}
fn list(alleles: &[Allele]) -> String {
    format!("[{}]", ParsingUtils::join(", ", alleles))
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
        info_order: InfoOrder,
        ahead: bool,
    ) -> Result<Self, Error> {
        let contig = b
            .contig
            .clone()
            .ok_or_else(|| Error::argument("Contig cannot be null"))?;
        let id =
            b.id.clone().filter(|s| !s.is_empty()).ok_or_else(|| {
                Error::argument("ID field cannot be the null or the empty string")
            })?;
        let filter_order: Vec<_> = b
            .filters
            .iter()
            .flatten()
            .map(|f| f.clone().unwrap_or_else(|| "null".to_owned()))
            .collect();
        let filters = b
            .filters
            .as_ref()
            .map(|_| filter_order.iter().cloned().collect());
        let mut common =
            CommonInfo::with_shared(b.source.clone(), b.log_error, filters, attributes, ahead)?;
        common.from_text = !b.fully_decoded;
        let input = b
            .alleles
            .as_ref()
            .ok_or_else(|| Error::argument("Alleles cannot be null"))?;
        let mut has_ref = false;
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
                if has_ref {
                    return Err(Error::argument(format!(
                    "Alleles for a VariantContext must contain at most one reference allele: {}",list(input))));
                }
                has_ref = true;
            }
        }
        if input.is_empty() {
            return Err(Error::argument(
                "Cannot create a VariantContext with an empty allele list",
            ));
        }
        if !has_ref {
            return Err(Error::argument(format!(
                "Alleles for a VariantContext must contain at least one reference allele: {}",
                list(input)
            )));
        }
        // The reference comes first, the others keep their order.
        let alleles = if input[0].isReference() {
            Arc::clone(input)
        } else {
            let (reference, others): (Vec<_>, Vec<_>) =
                input.iter().cloned().partition(Allele::isReference);
            reference.into_iter().chain(others).collect()
        };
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
            info_order,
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
            // A genotype that is not available has no alleles.
            for a in g.getAlleles() {
                if !self.hasAllele(a) && a.isCalled() {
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
        if s.is_empty() || !s.bytes().all(|b| matches!(b, b'!'..=b':' | b'<'..=b'~')) {
            return Err(Error::state(format!(
                "Filter '{s}' contains an illegal character. It must conform to the regex ;'{}",
                Self::VALID_FILTER
            )));
        }
        Ok(())
    }

    /// `fromVariant(self).genotypes(genotypes).makeOwned()` for a record that is not used again.
    /// The first constructor has checked and ordered the alleles.
    pub fn withGenotypesOwned(self, genotypes: GenotypesContext) -> Result<Self, Error> {
        let validated = self.filtersWereApplied();
        self.rebuilt(Some(genotypes), validated)
    }
    /// The same with other filters and, if there are any here, other genotypes. None stands for
    /// `unfiltered` and an empty list for `passFilters`.
    pub fn withFiltersOwned(
        mut self,
        filters: Option<Vec<String>>,
        genotypes: Option<GenotypesContext>,
    ) -> Result<Self, Error> {
        // The builder keeps the checks that the filters of the parent switch on.
        let validated = self.filtersWereApplied() || filters.is_some();
        self.filter_order.clear();
        let applied = filters.map(|names| {
            let mut unique = HashSet::with_capacity(names.len());
            for name in names {
                if unique.insert(name.clone()) {
                    self.filter_order.push(name);
                }
            }
            unique
        });
        self.common.replace_filters(applied);
        self.rebuilt(genotypes, validated)
    }
    fn rebuilt(
        mut self,
        genotypes: Option<GenotypesContext>,
        check_filters: bool,
    ) -> Result<Self, Error> {
        self.start = i64::from(self.getStart());
        self.stop = i64::from(self.getEnd());
        self.common = self.common.into_new_record()?;
        self.info_order.copy(Copying::PutAll);
        let check_genotypes = genotypes.is_some();
        if let Some(genotypes) = genotypes {
            genotypes.freeze();
            self.genotypes = Some(Arc::new(genotypes));
            self.genotype_counts = OnceLock::new();
            self.monomorphic = OnceLock::new();
        }
        if check_genotypes || check_filters {
            self.validateStop()?;
        }
        if check_genotypes {
            self.validate_genotypes()?;
        }
        if check_filters {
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
    pub(crate) fn shared_contig(&self) -> Arc<str> {
        Arc::clone(&self.contig)
    }
    /// The names of the attributes in the order of Java's getAttributes().
    pub fn info_order(&self) -> &[String] {
        self.info_order.list(Some(self.getAttributes()))
    }
    /// The filters in the order of Java's getFilters().
    pub fn filter_order(&self) -> &[String] {
        &self.filter_order
    }
    /// Another name of `info_order`.
    pub fn attributeKeysInIterationOrder(&self) -> &[String] {
        self.info_order()
    }
    /// Another name of `filter_order`.
    pub fn filtersInIterationOrder(&self) -> &[String] {
        self.filter_order()
    }
    pub fn getCommonInfo(&self) -> &CommonInfo {
        &self.common
    }
    // Only the shared builder adapter mutates a private snapshot.
    pub(super) fn mutable_common_info(&mut self) -> &mut CommonInfo {
        &mut self.common
    }
    pub fn getSource(&self) -> Option<&str> {
        self.common.getName()
    }
    pub fn hasID(&self) -> bool {
        &*self.id != C::EMPTY_ID_FIELD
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
            let alternates = self.getAlternateAlleles().iter();
            Self::type_of(
                self.getReference().length(),
                alternates
                    .filter(|a| !(ignoreNonRef && a.isNonRefAllele()))
                    .map(|a| (!a.isSymbolic()).then(|| a.length())),
            )
        })
    }
    /// The type for the length of the reference and those of the alternate alleles, where
    /// None stands for a symbolic allele.
    pub(crate) fn type_of(ref_len: i32, alternates: impl Iterator<Item = Option<i32>>) -> Type {
        let mut ty = None;
        for length in alternates {
            let next = match length {
                None => Type::SYMBOLIC,
                Some(n) if n != ref_len => Type::INDEL,
                Some(1) => Type::SNP,
                Some(_) => Type::MNP,
            };
            if ty.is_some_and(|v| v != next) {
                return Type::MIXED;
            }
            ty = Some(next);
        }
        ty.unwrap_or(Type::NO_VARIATION)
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
    /// The genotypes with a handle that outlives this record.
    /// The undecoded genotypes, if no other record can see whether they get decoded. The parser
    /// stays as it is. A record of a `streamingIterator` can give None as long as its batch
    /// exists; then use the genotypes as usual.
    #[doc(hidden)]
    pub fn getUnsharedUnparsedGenotypeData<D: Send + Sync + 'static>(&mut self) -> Option<Arc<D>> {
        Arc::get_mut(self.genotypes.as_mut()?)?.getUnparsedGenotypeData::<D>()
    }
    /// Genotypes that a VCF writer writes as this text. When anything else needs them, `change` makes
    /// each from the genotype of this record. It keeps the name of the sample.
    pub fn genotypesWithText(
        &self,
        text: Arc<String>,
        change: impl Fn(&Genotype) -> Genotype + Send + 'static,
    ) -> GenotypesContext {
        self.sharedGenotypes().with_text(text, change)
    }
    pub(super) fn sharedGenotypes(&self) -> Arc<GenotypesContext> {
        self.genotypes.clone().unwrap_or_else(|| {
            let mut empty = GenotypesContext::create();
            empty.immutable();
            Arc::new(empty)
        })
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
    /// The genotypes as a slice, if `getGenotype` finds one for each of these samples and
    /// at the position of the sample.
    pub(crate) fn genotypes_in_order_of(
        &self,
        samples: &[String],
    ) -> Result<Option<&[Arc<Genotype>]>, Error> {
        Ok(self.getGenotypes().in_order_of(samples)?)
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
        let keys = self.genotype_keys(header)?;
        Ok(keys.iter().map(|key| key.as_ref().to_owned()).collect())
    }
    /// `calcVCFGenotypeKeys` without a copy of each name.
    pub(crate) fn genotype_keys(&self, header: &VCFHeader) -> Result<Vec<Arc<str>>, Error> {
        // GT, then the others that a genotype keeps in fields of its own.
        static STANDARD: LazyLock<[Arc<str>; 6]> = LazyLock::new(|| {
            [
                C::GENOTYPE_KEY,
                C::GENOTYPE_QUALITY_KEY,
                C::DEPTH_KEY,
                C::GENOTYPE_ALLELE_DEPTHS,
                C::GENOTYPE_PL_KEY,
                C::GENOTYPE_FILTER_KEY,
            ]
            .map(Arc::from)
        });
        let mut keys = Vec::new();
        let mut saw_gt = false;
        let mut standard = [false; 5];
        for g in self.getGenotypes().iterator()? {
            g.withExtendedAttributes(|attributes| attributes.add_new_keys(&mut keys));
            saw_gt |= g.isAvailable();
            let present = [g.hasGQ(), g.hasDP(), g.hasAD(), g.hasPL(), g.isFiltered()];
            for (seen, present) in standard.iter_mut().zip(present) {
                *seen |= present;
            }
        }
        for (seen, key) in standard.into_iter().zip(&STANDARD[1..]) {
            if seen && !keys.contains(key) {
                keys.push(Arc::clone(key));
            }
        }
        keys.sort_by(|a, b| a.javaCompareTo(b).cmp(&0));
        if saw_gt || (keys.is_empty() && header.hasGenotypingData()) {
            keys.insert(0, Arc::clone(&STANDARD[0]));
        }
        Ok(keys)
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
        if !rederiveAllelesFromGenotypes {
            let selected: HashSet<&str> = names.iter().map(AsRef::as_ref).collect();
            let present = self.getSampleNames()?;
            if present
                .iter()
                .all(|name| name.is_some_and(|s| selected.contains(s)))
            {
                return Ok(self.clone());
            }
        }
        let subset = self.getGenotypesForSamples(names)?;
        let alleles = if rederiveAllelesFromGenotypes {
            let mut observed = vec![self.getReference()];
            for a in subset.iterator()?.flat_map(|g| g.getAlleles()) {
                if a.isCalled() && !observed.contains(&a) {
                    observed.push(a);
                }
            }
            self.alleles
                .iter()
                .filter(|a| observed.contains(a))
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
        builder.decoded_attributes(info, Some(10));
        let mut genotypes = GenotypesContext::create();
        if self.getGenotypes().copied_alleles() {
            genotypes.setCopiedAlleles();
        }
        for g in self.getGenotypes().iterator()? {
            let decoded = self.decode_attributes(&g.getExtendedAttributes(), header, true, None)?;
            genotypes.add(
                GenotypeBuilder::fromGenotype(g)
                    .attributes(&decoded)?
                    .make(),
            )?;
        }
        builder
            .genotypesNoValidation(genotypes)
            .fullyDecoded(true)
            .make()
    }
    // Equivalence: EQH-INFO-BCF
    fn decode_attributes(
        &self,
        attributes: &VariantAttributes,
        header: &VCFHeader,
        lenient: bool,
        arrays: Option<&HashMap<String, VariantBoxedArray>>,
    ) -> Result<VariantAttributes, Error> {
        if attributes.is_empty() {
            return Ok(VariantAttributes::new());
        }
        let mut result = attributes.emptied();
        // A codec sizes the map of a genotype from the FORMAT column, which is not known here.
        // The order decides which of several errors is reported.
        let genotype_order = InfoOrder::default();
        let fields = if std::ptr::eq(attributes, self.getAttributes()) {
            self.info_order()
        } else {
            genotype_order.list(Some(attributes))
        };
        for field in fields {
            let field = field.as_str();
            if field == C::GENOTYPE_FILTER_KEY {
                continue;
            }
            let format = VariantContextUtils::getMetaDataForField(header, field)?;
            let array = arrays.and_then(|fields| fields.get(field));
            let counted = !lenient
                && format.getCountType() != Count::UNBOUNDED
                && format.getType() != FieldType::Flag;
            let check_count = |observed: usize| -> Result<(), Error> {
                let expected = format.getCountForVariantContext(self)?;
                if observed as i32 != expected {
                    return Err(TribbleException::invalidHeader(&format!(
                        "Discordant field size detected for field {field} at {}:{}.  Field had {observed} values but the header says this should have {expected} values based on header record {format}",
                        self.contig,self.getStart())).into());
                }
                Ok(())
            };
            // The decoded form of a text without missing parts is its present value, unless
            // it holds numbers or likelihoods.
            if let (None, Some(Stored::Text(text)), FieldType::String | FieldType::Character) =
                (array, attributes.get_stored(field), format.getType())
            {
                if field != C::GENOTYPE_PL_KEY
                    && text.split(',').all(|part| part != C::MISSING_VALUE_v4)
                {
                    if counted {
                        check_count(text.split(',').count())?;
                    }
                    result.put_from(attributes, field, None);
                    continue;
                }
            }
            let value = &attributes[field];
            // Object arrays pass through unchanged, including String[].
            // The separate view retains identity. Its private record keeps
            // only the element projection required by the ordinary builder.
            let decoded = if let Some(array) = array {
                Value::List(array.toList())
            } else {
                self.decode_value(field, value, format)?
            };
            if !matches!(decoded, Value::Null) && counted {
                // HTSJDK only measures a decoded List. Primitive arrays remain
                // one INFO value even though getAttributeAsList boxes their
                // elements. Do this check before forcing any lazy genotypes.
                let observed = match &decoded {
                    Value::List(xs) if array.is_none() => xs.len(),
                    Value::Alleles(xs) => xs.len(),
                    _ => 1,
                };
                check_count(observed)?;
            }
            result.put_from(attributes, field, Some(decoded));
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
            formatFixed(self.getPhredScaledQual(), 2)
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
        if self.getGenotypes().isLazyWithData() && !self.getGenotypes().is_changed_text() {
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
            .info_order()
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
    use super::formatFixed;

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
            assert_eq!(formatFixed(quality, 2), expected);
        }
    }
}
