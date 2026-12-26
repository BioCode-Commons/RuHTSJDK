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

//! Genotype classification, display, filtering and typed VCF attributes.
#![allow(non_snake_case, non_upper_case_globals)]
use super::{
    genotype_likelihoods::parse_vcf_double, Allele, FastGenotype, GenotypeLikelihoods, GenotypeType,
};
use crate::htsjdk::{
    samtools::util::{FormatUtil, JavaComparable},
    tribble::util::ParsingUtils,
    variant::vcf::VCFConstants as C,
};
use std::{
    collections::{BTreeSet, HashMap},
    fmt::{self, Display},
};

/// FastGenotype is HTSJDK's concrete implementation of Genotype.
pub type Genotype = FastGenotype;
pub type VariantAttributes = HashMap<String, VariantAttribute>;

/// A typed PL attribute retains the lazy string representation. Cloning
/// an attribute shares its immutable likelihoods and their decoding cache.
#[derive(Debug, Clone)]
pub struct VariantLikelihoods(std::sync::Arc<GenotypeLikelihoods>);
impl VariantLikelihoods {
    pub fn fromPLField(value: impl Into<String>) -> Self {
        Self(std::sync::Arc::new(GenotypeLikelihoods::fromPLField(value)))
    }
}
impl std::ops::Deref for VariantLikelihoods {
    type Target = GenotypeLikelihoods;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl PartialEq for VariantLikelihoods {
    fn eq(&self, other: &Self) -> bool {
        self.0.equals(&other.0).unwrap_or(false)
    }
}
impl Display for VariantLikelihoods {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getAsString().map_err(|_| fmt::Error)?)
    }
}

/// Object-valued VCF attributes. An absent key is distinct from a key set
/// to Null. Missing models the shared VCF missing-value string, which the
/// deprecated integer getter tests by identity.
#[derive(Debug, Clone, PartialEq)]
pub enum VariantAttribute {
    Null,
    Missing,
    String(String),
    Integer(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Boolean(bool),
    Character(char),
    Allele(Allele),
    Likelihoods(VariantLikelihoods),
    List(Vec<Self>),
    Alleles(Vec<Allele>),
    Integers(Vec<i32>),
    Doubles(Vec<f64>),
}
macro_rules! attr_from {
    ($type:ty,$case:ident) => {
        impl From<$type> for VariantAttribute {
            fn from(value: $type) -> Self {
                Self::$case(value)
            }
        }
    };
}
attr_from!(String, String);
attr_from!(i32, Integer);
attr_from!(i64, Long);
attr_from!(f32, Float);
attr_from!(f64, Double);
attr_from!(bool, Boolean);
attr_from!(char, Character);
attr_from!(Allele, Allele);
attr_from!(VariantLikelihoods, Likelihoods);
attr_from!(Vec<VariantAttribute>, List);
attr_from!(Vec<Allele>, Alleles);
attr_from!(Vec<i32>, Integers);
attr_from!(Vec<f64>, Doubles);
impl From<&str> for VariantAttribute {
    fn from(s: &str) -> Self {
        Self::String(s.to_owned())
    }
}
impl From<&String> for VariantAttribute {
    fn from(s: &String) -> Self {
        Self::String(s.clone())
    }
}
impl VariantAttribute {
    /// Convert the result of Allele.getBaseString while preserving the
    /// shared missing-value identity returned for a no-call. An independently
    /// allocated "." string remains an ordinary String attribute.
    pub fn fromAlleleBases(allele: &Allele) -> Self {
        if allele.isNoCall() {
            Self::Missing
        } else {
            Self::String(allele.getBaseString())
        }
    }
    pub(super) fn java_class(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Missing | Self::String(_) => "java.lang.String",
            Self::Integer(_) => "java.lang.Integer",
            Self::Long(_) => "java.lang.Long",
            Self::Float(_) => "java.lang.Float",
            Self::Double(_) => "java.lang.Double",
            Self::Boolean(_) => "java.lang.Boolean",
            Self::Character(_) => "java.lang.Character",
            Self::Allele(_) => "htsjdk.variant.variantcontext.SimpleAllele",
            Self::Likelihoods(_) => "htsjdk.variant.variantcontext.GenotypeLikelihoods",
            Self::List(_) | Self::Alleles(_) | Self::Integers(_) | Self::Doubles(_) => {
                "java.util.ArrayList"
            }
        }
    }
    pub(super) fn string_cast(&self) -> Result<&str, GenotypeError> {
        match self {
            Self::String(text) => Ok(text),
            Self::Missing => Ok(C::MISSING_VALUE_v4),
            Self::Allele(_) | Self::Likelihoods(_) => {
                let class = self.java_class();
                Err(GenotypeError::ClassCast(format!("class {class} cannot be cast to class java.lang.String ({class} is in unnamed module of loader 'app'; java.lang.String is in module java.base of loader 'bootstrap')")))
            }
            other => {
                let class = other.java_class();
                Err(GenotypeError::ClassCast(format!("class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')")))
            }
        }
    }
    pub(super) fn as_int(&self, defaultValue: i32) -> Result<i32, GenotypeError> {
        match self {
            Self::Null | Self::Missing => Ok(defaultValue),
            Self::Integer(i) => Ok(*i),
            other => FormatUtil::new()
                .parseInt(other.string_cast()?)
                .map_err(GenotypeError::NumberFormat),
        }
    }
    pub(super) fn as_double(&self, defaultValue: f64) -> Result<f64, GenotypeError> {
        match self {
            Self::Null => Ok(defaultValue),
            Self::Double(d) => Ok(*d),
            other => parse_vcf_double(other.string_cast()?)
                .map_err(|e| GenotypeError::NumberFormat(e.to_string())),
        }
    }
}

// Determine exactly whether the binary value lies halfway between two
// decimal values at the chosen scale. Promoting f32 to f64 is lossless.
// For x = odd * 2^power, x * 10^scale has fractional part 1/2 precisely
// when power + scale == -1 and any negative powers of five cancel.
fn decimal_halfway(value: f64, scale: i32) -> bool {
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let significand = (bits & ((1u64 << 52) - 1)) | (u64::from(exponent != 0) << 52);
    let zeros = significand.trailing_zeros();
    let power = exponent.max(1) - 1023 - 52 + zeros as i32;
    if power + scale != -1 {
        return false;
    }
    if scale >= 0 {
        return true;
    }
    5u64.checked_pow(scale.unsigned_abs())
        .is_some_and(|divisor| (significand >> zeros).is_multiple_of(divisor))
}

fn real_text<T>(x: T) -> String
where
    T: Into<f64> + Copy + fmt::Debug + fmt::LowerExp,
{
    let value = x.into();
    if value.is_nan() {
        return "NaN".into();
    }
    if value == f64::INFINITY {
        return "Infinity".into();
    }
    if value == f64::NEG_INFINITY {
        return "-Infinity".into();
    }
    if value == 0.0 {
        return format!("{x:?}");
    }
    // Shortest Rust conversion may select the upper candidate on a tie.
    // Keep its precision and explicitly round the original binary value
    // to nearest even at exactly that precision, as Java does.
    if (1e-3..1e7).contains(&value.abs()) {
        let text = format!("{x:?}");
        if let Some((_, fraction)) = text.split_once('.') {
            let precision = fraction.len();
            if decimal_halfway(value, precision as i32) {
                return format!("{value:.precision$}");
            }
        }
        return text;
    }
    let text = format!("{x:e}");
    let (mantissa, exponent) = text.split_once('e').expect("finite scientific number");
    if let Some((_, fraction)) = mantissa.split_once('.') {
        let precision = fraction.len();
        let scale = precision as i32 - exponent.parse::<i32>().expect("decimal exponent");
        if decimal_halfway(value, scale) {
            return format!("{value:.precision$E}");
        }
        text.replace('e', "E")
    } else {
        format!("{x:.1e}").replace('e', "E")
    }
}
impl Display for VariantAttribute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("null"),
            Self::Missing => f.write_str(C::MISSING_VALUE_v4),
            Self::String(s) => f.write_str(s),
            Self::Integer(x) => x.fmt(f),
            Self::Long(x) => x.fmt(f),
            Self::Float(x) => f.write_str(&real_text(*x)),
            Self::Double(x) => f.write_str(&real_text(*x)),
            Self::Boolean(x) => x.fmt(f),
            Self::Character(x) => x.fmt(f),
            Self::Allele(a) => a.fmt(f),
            Self::Likelihoods(gl) => gl.fmt(f),
            Self::List(v) => write!(f, "[{}]", ParsingUtils::join(", ", v)),
            Self::Alleles(v) => write!(f, "[{}]", ParsingUtils::join(", ", v)),
            Self::Integers(v) => write!(f, "[{}]", ParsingUtils::join(", ", v)),
            Self::Doubles(v) => write!(
                f,
                "[{}]",
                ParsingUtils::join(", ", v.iter().copied().map(real_text))
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GenotypeError {
    IllegalArgument(String),
    IndexOutOfBounds(String),
    NullPointer(String),
    NumberFormat(String),
    ClassCast(String),
}
impl GenotypeError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IndexOutOfBounds(_) => "java.lang.IndexOutOfBoundsException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
            Self::ClassCast(_) => "java.lang.ClassCastException",
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::IllegalArgument(s)
            | Self::IndexOutOfBounds(s)
            | Self::NullPointer(s)
            | Self::NumberFormat(s)
            | Self::ClassCast(s) => s,
        }
    }
}
impl Display for GenotypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for GenotypeError {}

impl FastGenotype {
    pub const serialVersionUID: i64 = 1;
    pub const PRIMARY_KEYS: [&'static str; 6] = [
        C::GENOTYPE_FILTER_KEY,
        C::GENOTYPE_KEY,
        C::GENOTYPE_QUALITY_KEY,
        C::DEPTH_KEY,
        C::GENOTYPE_ALLELE_DEPTHS,
        C::GENOTYPE_PL_KEY,
    ];
    pub const PHASED_ALLELE_SEPARATOR: &'static str = "|";
    pub const UNPHASED_ALLELE_SEPARATOR: &'static str = "/";
    pub fn hasRefAllele(&self) -> bool {
        self.alleles.iter().any(Allele::isReference)
    }
    pub fn hasAltAllele(&self) -> bool {
        self.alleles
            .iter()
            .any(|a| a.isCalled() && a.isNonReference())
    }
    pub fn countAllele(&self, allele: &Allele) -> i32 {
        self.alleles.iter().filter(|a| *a == allele).count() as i32
    }
    pub fn getPloidy(&self) -> i32 {
        self.alleles.len() as i32
    }
    pub fn getSampleName(&self) -> Option<&str> {
        self.sample.as_deref()
    }
    pub fn hasPL(&self) -> bool {
        self.pl.is_some()
    }
    pub fn hasAD(&self) -> bool {
        self.ad.is_some()
    }
    pub fn hasGQ(&self) -> bool {
        self.gq != -1
    }
    pub fn hasDP(&self) -> bool {
        self.dp != -1
    }

    pub fn getType(&self) -> GenotypeType {
        *self.kind.get_or_init(|| self.determineType())
    }
    pub fn determineType(&self) -> GenotypeType {
        use GenotypeType::*;
        let Some(first) = self.alleles.first() else {
            return UNAVAILABLE;
        };
        if self.alleles.iter().any(Allele::isNoCall) {
            return if self.alleles.iter().any(Allele::isCalled) {
                MIXED
            } else {
                NO_CALL
            };
        }
        if self.alleles.iter().any(|a| a != first) {
            HET
        } else if first.isReference() {
            HOM_REF
        } else {
            HOM_VAR
        }
    }
    pub fn isHom(&self) -> bool {
        self.isHomRef() || self.isHomVar()
    }
    pub fn isHomRef(&self) -> bool {
        self.getType() == GenotypeType::HOM_REF
    }
    pub fn isHomVar(&self) -> bool {
        self.getType() == GenotypeType::HOM_VAR
    }
    pub fn isHet(&self) -> bool {
        self.getType() == GenotypeType::HET
    }
    pub fn isHetNonRef(&self) -> bool {
        // HTSJDK's polyploid check intentionally considers only the first pair.
        self.isHet() && self.alleles[0].isNonReference() && self.alleles[1].isNonReference()
    }
    pub fn isNoCall(&self) -> bool {
        self.getType() == GenotypeType::NO_CALL
    }
    pub fn isCalled(&self) -> bool {
        !self.isNoCall() && self.isAvailable()
    }
    pub fn isMixed(&self) -> bool {
        self.getType() == GenotypeType::MIXED
    }
    pub fn isAvailable(&self) -> bool {
        self.getType() != GenotypeType::UNAVAILABLE
    }

    pub fn hasLikelihoods(&self) -> bool {
        self.hasPL()
    }
    pub fn getLikelihoodsString(&self) -> String {
        self.getLikelihoods().map_or_else(
            || C::MISSING_VALUE_v4.into(),
            |l| l.toString().expect("PL vector is present"),
        )
    }
    pub fn getLikelihoods(&self) -> Option<GenotypeLikelihoods> {
        self.getPL().map(GenotypeLikelihoods::fromPLs)
    }
    pub fn isNonInformative(&self) -> bool {
        self.getPL().is_none_or(|v| v.iter().all(|&n| n == 0))
    }

    pub fn getGenotypeString(&self) -> String {
        self.getGenotypeStringWithReferenceState(true)
    }
    pub fn getGenotypeStringWithReferenceState(&self, ignoreRefState: bool) -> String {
        if self.alleles.is_empty() {
            return "NA".into();
        }
        let separator = if self.isPhased() {
            Self::PHASED_ALLELE_SEPARATOR
        } else {
            Self::UNPHASED_ALLELE_SEPARATOR
        };
        if ignoreRefState {
            ParsingUtils::join(separator, self.alleles.iter().map(Allele::getBaseString))
        } else if self.isPhased() {
            ParsingUtils::join(separator, self.getAlleles())
        } else {
            let mut sorted: Vec<_> = self.alleles.iter().collect();
            sorted.sort_unstable();
            ParsingUtils::join(separator, sorted)
        }
    }
    pub fn getAlleleStrings(&self) -> Vec<String> {
        self.alleles.iter().map(Allele::getBaseString).collect()
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
    pub fn toBriefString(&self) -> String {
        format!(
            "{}:Q{}",
            self.getGenotypeStringWithReferenceState(false),
            self.gq
        )
    }
    pub fn compareTo(&self, other: &Self) -> Result<i32, GenotypeError> {
        let left=self.getSampleName().ok_or_else(||GenotypeError::NullPointer(
            "Cannot invoke \"String.compareTo(String)\" because the return value of \"htsjdk.variant.variantcontext.Genotype.getSampleName()\" is null".into()
        ))?;
        let right = other.getSampleName().ok_or_else(|| {
            GenotypeError::NullPointer(
                "Cannot read field \"value\" because \"anotherString\" is null".into(),
            )
        })?;
        Ok(left.javaCompareTo(right))
    }
    pub fn sameGenotype(&self, other: &Self) -> bool {
        self.sameGenotypeWithPhase(other, true)
    }
    pub fn sameGenotypeWithPhase(&self, other: &Self, ignorePhase: bool) -> bool {
        if self.getPloidy() != other.getPloidy() {
            return false;
        }
        if !ignorePhase {
            return self.alleles == other.alleles;
        }
        // TreeSet equality ignores multiplicities once the ploidies agree.
        self.alleles.iter().collect::<BTreeSet<_>>()
            == other.alleles.iter().collect::<BTreeSet<_>>()
    }
    pub fn hasExtendedAttribute(&self, key: &str) -> bool {
        self.withExtendedAttributes(|attrs| attrs.contains_key(key))
    }
    pub fn getExtendedAttribute(&self, key: &str) -> Option<VariantAttribute> {
        self.withExtendedAttribute(key, |value| value.cloned())
    }
    /// Inspect a single annotation without cloning its string or array.
    /// The callback runs under the map's read lock and must not re-enter it.
    #[inline]
    pub fn withExtendedAttribute<R>(
        &self,
        key: &str,
        read: impl FnOnce(Option<&VariantAttribute>) -> R,
    ) -> R {
        self.withExtendedAttributes(|attrs| read(attrs.get(key)))
    }
    pub fn getExtendedAttributeOrDefault(
        &self,
        key: &str,
        defaultValue: VariantAttribute,
    ) -> VariantAttribute {
        self.getExtendedAttribute(key).unwrap_or(defaultValue)
    }
    pub fn getFilters(&self) -> Option<&str> {
        self.filters.as_deref()
    }
    pub fn isFiltered(&self) -> bool {
        self.filters.is_some()
    }
    #[deprecated(note = "Use hasGQ")]
    pub fn hasLog10PError(&self) -> bool {
        self.hasGQ()
    }
    #[deprecated(note = "Use getGQ for the Phred-scaled value")]
    pub fn getLog10PError(&self) -> f64 {
        f64::from(self.gq) / -10.0
    }
    #[deprecated(note = "Use getGQ")]
    pub fn getPhredScaledQual(&self) -> i32 {
        self.gq
    }

    #[deprecated(note = "Use getExtendedAttribute for typed access")]
    pub fn getAttributeAsString<'a>(
        &self,
        key: &str,
        defaultValue: impl Into<Option<&'a str>>,
    ) -> Option<String> {
        match self.getExtendedAttribute(key) {
            None | Some(VariantAttribute::Null) => defaultValue.into().map(str::to_owned),
            Some(value) => Some(value.to_string()),
        }
    }
    #[deprecated(note = "Use getExtendedAttribute for typed access")]
    pub fn getAttributeAsInt(&self, key: &str, defaultValue: i32) -> Result<i32, GenotypeError> {
        self.withExtendedAttributes(|attrs| {
            attrs
                .get(key)
                .map_or(Ok(defaultValue), |v| v.as_int(defaultValue))
        })
    }
    #[deprecated(note = "Use getExtendedAttribute for typed access")]
    pub fn getAttributeAsDouble(&self, key: &str, defaultValue: f64) -> Result<f64, GenotypeError> {
        self.withExtendedAttributes(|attrs| {
            attrs
                .get(key)
                .map_or(Ok(defaultValue), |v| v.as_double(defaultValue))
        })
    }
    pub fn getAnyAttribute(&self, key: &str) -> Option<VariantAttribute> {
        match key {
            C::GENOTYPE_KEY => Some(self.alleles.to_vec().into()),
            C::GENOTYPE_QUALITY_KEY => Some(self.gq.into()),
            C::GENOTYPE_ALLELE_DEPTHS => Some(self.getAD().unwrap_or_default().to_vec().into()),
            C::GENOTYPE_PL_KEY => Some(self.getPL().unwrap_or_default().to_vec().into()),
            C::DEPTH_KEY => Some(self.dp.into()),
            C::GENOTYPE_FILTER_KEY => self.getFilters().map(Into::into),
            _ => self.getExtendedAttribute(key),
        }
    }
    pub fn hasAnyAttribute(&self, key: &str) -> bool {
        match key {
            C::GENOTYPE_KEY => self.isAvailable(),
            C::GENOTYPE_QUALITY_KEY => self.hasGQ(),
            C::GENOTYPE_ALLELE_DEPTHS => self.hasAD(),
            C::GENOTYPE_PL_KEY => self.hasPL(),
            C::DEPTH_KEY => self.hasDP(),
            C::GENOTYPE_FILTER_KEY => true,
            _ => self.hasExtendedAttribute(key),
        }
    }
    pub fn sortedString(attributes: &VariantAttributes) -> String {
        if attributes.is_empty() {
            String::new()
        } else {
            format!(" {}", ParsingUtils::sortedString(attributes))
        }
    }
    pub fn toStringIfExists(name: &str, value: i32) -> String {
        if value == -1 {
            String::new()
        } else {
            format!(" {name} {value}")
        }
    }
    pub fn toStringIfExistsString(name: &str, value: Option<&str>) -> String {
        value.map_or_else(String::new, |v| format!(" {name} {v}"))
    }
    pub fn toStringIfExistsArray(name: &str, values: Option<&[i32]>) -> String {
        values.map_or_else(String::new, |v| {
            format!(" {name} {}", ParsingUtils::join(",", v))
        })
    }
    pub fn hasForbiddenKey(attributes: &VariantAttributes) -> bool {
        Self::PRIMARY_KEYS
            .iter()
            .any(|key| attributes.contains_key(*key))
    }
    pub fn isForbiddenKey(key: &str) -> bool {
        Self::PRIMARY_KEYS.contains(&key)
    }
}
impl Display for FastGenotype {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "[{} {}{}{}{}{}{}{}]",
            self.getSampleName().unwrap_or("null"),
            self.getGenotypeStringWithReferenceState(false),
            Self::toStringIfExists(C::GENOTYPE_QUALITY_KEY, self.gq),
            Self::toStringIfExists(C::DEPTH_KEY, self.dp),
            Self::toStringIfExistsArray(C::GENOTYPE_ALLELE_DEPTHS, self.getAD()),
            Self::toStringIfExistsArray(C::GENOTYPE_PL_KEY, self.getPL()),
            Self::toStringIfExistsString(C::GENOTYPE_FILTER_KEY, self.getFilters()),
            self.withExtendedAttributes(Self::sortedString)
        )
    }
}
