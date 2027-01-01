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

//! Lazy VCF genotype likelihoods, diploid PL indices and general-ploidy ordering.
#![allow(non_snake_case, non_upper_case_globals)]
use super::{Allele, GenotypeNumLikelihoodsCache, GenotypeType};
use crate::htsjdk::{
    samtools::util::FormatUtil,
    tribble::TribbleException,
    variant::{
        utils::{
            BinomialCoefficientError, BinomialCoefficientUtil, GeneralUtils, GeneralUtilsError,
        },
        vcf::VCFConstants,
    },
};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt,
    sync::{LazyLock, OnceLock},
};

#[derive(Debug)]
pub enum GenotypeLikelihoodsError {
    IllegalArgument(String),
    IllegalState(String),
    ArrayIndexOutOfBounds(String),
    IndexOutOfBounds(String),
    NegativeArraySize(String),
    NumberFormat(String),
    Arithmetic(Option<String>),
    NullPointer(String),
    Tribble(TribbleException),
}
use GenotypeLikelihoodsError as Error;

impl GenotypeLikelihoodsError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::ArrayIndexOutOfBounds(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::IndexOutOfBounds(_) => "java.lang.IndexOutOfBoundsException",
            Self::NegativeArraySize(_) => "java.lang.NegativeArraySizeException",
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
            Self::Arithmetic(_) => "java.lang.ArithmeticException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::Tribble(e) => e.getClassName(),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::IllegalArgument(s)
            | Self::IllegalState(s)
            | Self::ArrayIndexOutOfBounds(s)
            | Self::IndexOutOfBounds(s)
            | Self::NegativeArraySize(s)
            | Self::NumberFormat(s)
            | Self::NullPointer(s) => Some(s.clone()),
            Self::Arithmetic(s) => s.clone(),
            Self::Tribble(e) => e.getMessageOption(),
        }
    }
    fn array(index: i32, len: usize) -> Self {
        Self::ArrayIndexOutOfBounds(format!("Index {index} out of bounds for length {len}"))
    }
    fn tribble(message: impl Into<String>) -> Self {
        Self::Tribble(TribbleException::new(message))
    }
}
impl fmt::Display for GenotypeLikelihoodsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .as_deref()
                .unwrap_or_else(|| self.className()),
        )
    }
}
impl std::error::Error for GenotypeLikelihoodsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Tribble(e) => Some(e),
            _ => None,
        }
    }
}
impl From<BinomialCoefficientError> for GenotypeLikelihoodsError {
    fn from(value: BinomialCoefficientError) -> Self {
        match value {
            BinomialCoefficientError::IllegalArgument(s) => Self::IllegalArgument(s),
            BinomialCoefficientError::Arithmetic => Self::Arithmetic(None),
        }
    }
}
impl From<GeneralUtilsError> for GenotypeLikelihoodsError {
    fn from(value: GeneralUtilsError) -> Self {
        match value {
            GeneralUtilsError::IllegalArgument => Self::IllegalArgument(value.getMessage()),
            GeneralUtilsError::IndexOutOfBounds { index, length } => Self::array(index, length),
        }
    }
}

/// Allele indices in the context's allele list, with reference at index 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GenotypeLikelihoodsAllelePair {
    pub alleleIndex1: i32,
    pub alleleIndex2: i32,
}
impl GenotypeLikelihoodsAllelePair {
    pub const fn new(alleleIndex1: i32, alleleIndex2: i32) -> Self {
        Self {
            alleleIndex1,
            alleleIndex2,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GenotypeLikelihoods {
    vector: OnceLock<Vec<f64>>,
    field: OnceLock<String>,
}
impl GenotypeLikelihoods {
    pub const MAX_PL: i32 = i32::MAX;
    pub const MAX_DIPLOID_ALT_ALLELES_THAT_CAN_BE_GENOTYPED: i32 = 50;
    pub const PLindexConversion: [i32; 10] = [0, 1, 3, 6, 2, 4, 7, 5, 8, 9];

    /// Preserve the original PL spelling. Parsing is deferred until a
    /// numerical representation is requested.
    pub fn fromPLField(PLs: impl Into<String>) -> Self {
        Self {
            field: OnceLock::from(Into::<String>::into(PLs)),
            vector: OnceLock::new(),
        }
    }
    #[deprecated(note = "Legacy GL fields use log10 likelihoods. Current VCF files use PL.")]
    pub fn fromGLField(GLs: &str) -> Result<Self, Error> {
        let mut vector = Vec::new();
        let mut missing = 0;
        for value in fields(GLs) {
            if value == VCFConstants::MISSING_VALUE_v4 {
                missing += 1;
            } else {
                vector.push(parse_vcf_double(value)?);
            }
        }
        if missing == 0 {
            return Ok(Self::fromLog10Likelihoods(vector));
        }
        if !vector.is_empty() {
            return Err(Error::tribble("partial missing values for GL field"));
        }
        Ok(Self {
            field: OnceLock::new(),
            vector: OnceLock::new(),
        })
    }
    pub fn fromLog10Likelihoods(log10Likelihoods: impl Into<Vec<f64>>) -> Self {
        Self {
            field: OnceLock::new(),
            vector: OnceLock::from(Into::<Vec<f64>>::into(log10Likelihoods)),
        }
    }
    pub fn fromPLs(pls: &[i32]) -> Self {
        Self::fromLog10Likelihoods(
            pls.iter()
                .map(|&p| f64::from(p) / -10.0)
                .collect::<Vec<_>>(),
        )
    }

    pub fn getAsVector(&self) -> Result<Option<&[f64]>, Error> {
        if let Some(v) = self.vector.get() {
            return Ok(Some(v));
        }
        let Some(raw) = self.field.get() else {
            return Ok(None);
        };
        if raw == VCFConstants::MISSING_VALUE_v4 {
            return Ok(None);
        }
        // Most PL values are ordinary ASCII integers. Java also accepts
        // decimal digits from the BMP, which FormatUtil handles on fallback.
        let mut parsed = Vec::with_capacity(3);
        for token in fields(raw) {
            let value = token
                .parse::<i32>()
                .or_else(|_| FormatUtil::new().parseInt(token))
                .map_err(|_| {
                    Error::tribble(format!("The GL/PL tag contains non-integer values: {raw}"))
                })?;
            parsed.push(f64::from(value) / -10.0);
        }
        Ok(Some(self.vector.get_or_init(|| parsed)))
    }
    /// Mutable view of the internal array. As in HTSJDK, changing it does
    /// not invalidate an existing cached string.
    pub fn getAsVectorMut(&mut self) -> Result<Option<&mut [f64]>, Error> {
        self.getAsVector()?;
        Ok(self.vector.get_mut().map(Vec::as_mut_slice))
    }
    pub fn getAsPLs(&self) -> Result<Option<Vec<i32>>, Error> {
        Ok(self.getAsVector()?.map(|v| Self::GLsToPLs(v).collect()))
    }
    pub fn getAsString(&self) -> Result<&str, Error> {
        if let Some(raw) = self.field.get() {
            return Ok(raw);
        }
        let Some(v) = self.vector.get() else {
            return Err(Error::tribble("BUG: Attempted to get likelihoods as strings and neither the vector nor the string is set!"));
        };
        Ok(self.field.get_or_init(|| {
            use std::fmt::Write;
            let mut text = String::with_capacity(v.len().saturating_mul(4));
            for pl in Self::GLsToPLs(v) {
                if !text.is_empty() {
                    text.push(',');
                }
                // Most fields contain small, nonnegative decimal integers.
                // Keep the full range, including MAX_PL, on the same path.
                if pl < 10 {
                    text.push(char::from(b'0' + pl as u8));
                } else if pl < 100 {
                    text.push(char::from(b'0' + (pl / 10) as u8));
                    text.push(char::from(b'0' + (pl % 10) as u8));
                } else {
                    write!(text, "{pl}").expect("writing to a String");
                }
            }
            text
        }))
    }
    pub fn toString(&self) -> Result<String, Error> {
        self.getAsString().map(str::to_owned)
    }
    pub fn equals(&self, other: &Self) -> Result<bool, Error> {
        if std::ptr::eq(self, other) {
            return Ok(true);
        }
        // Keep left-to-right parsing, including errors on the right
        // when the left field is missing.
        Ok(match (self.getAsVector()?, other.getAsVector()?) {
            (None, None) => true,
            (Some(a), Some(b)) if a.len() == b.len() => Self::GLsToPLs(a).eq(Self::GLsToPLs(b)),
            _ => false,
        })
    }
    pub fn hashCode(&self) -> Result<i32, Error> {
        Ok(self.getAsVector()?.map_or(0, |v| {
            Self::GLsToPLs(v).fold(1_i32, |hash, x| hash.wrapping_mul(31).wrapping_add(x))
        }))
    }

    pub fn getAsMap(
        &self,
        normalizeFromLog10: bool,
    ) -> Result<Option<BTreeMap<GenotypeType, f64>>, Error> {
        let Some(values) = self.getAsVector()? else {
            return if normalizeFromLog10 {
                Err(Error::NullPointer(
                    "Cannot read the array length because \"array\" is null".into(),
                ))
            } else {
                Ok(None)
            };
        };
        let values = if normalizeFromLog10 {
            Cow::Owned(GeneralUtils::normalizeFromLog10(values)?)
        } else {
            Cow::Borrowed(values)
        };
        let mut result = BTreeMap::new();
        for genotype in [
            GenotypeType::HOM_REF,
            GenotypeType::HET,
            GenotypeType::HOM_VAR,
        ] {
            let i = genotype.ordinal() - 1;
            let value = values
                .get(i as usize)
                .ok_or_else(|| Error::array(i, values.len()))?;
            result.insert(genotype, *value);
        }
        Ok(Some(result))
    }

    #[deprecated(note = "This overload assumes a biallelic diploid site")]
    pub fn getLog10GQByType(&self, genotype: GenotypeType) -> Result<f64, Error> {
        Self::getGQLog10FromLikelihoods(genotype.ordinal() - 1, self.getAsVector()?)
    }
    /// Both Genotype and VariantContext overloads operate on their allele
    /// lists. The inputs may be slices or records implementing AsRef<[Allele]>.
    pub fn getLog10GQ(
        &self,
        genotype: impl AsRef<[Allele]>,
        context: impl AsRef<[Allele]>,
    ) -> Result<f64, Error> {
        let genotype = genotype.as_ref();
        let context = context.as_ref();
        let index = |i: usize| -> Result<i32, Error> {
            let allele = genotype.get(i).ok_or_else(|| {
                Error::IndexOutOfBounds(format!(
                    "Index {i} out of bounds for length {}",
                    genotype.len()
                ))
            })?;
            Ok(context
                .iter()
                .position(|a| a == allele)
                .map_or(-1, |x| x as i32))
        };
        let pl_index = Self::calculatePLindex(index(0)?, index(1)?);
        Self::getGQLog10FromLikelihoods(pl_index, self.getAsVector()?)
    }

    pub fn getGQLog10FromLikelihoods(
        chosen: i32,
        likelihoods: Option<&[f64]>,
    ) -> Result<f64, Error> {
        let Some(likelihoods) = likelihoods else {
            return Ok(f64::NEG_INFINITY);
        };
        let value = *likelihoods
            .get(chosen as usize)
            .ok_or_else(|| Error::array(chosen, likelihoods.len()))?;
        let mut best_other = f64::NEG_INFINITY;
        for (i, &v) in likelihoods.iter().enumerate() {
            if i != chosen as usize && v >= best_other {
                best_other = v;
            }
        }
        let difference = value - best_other;
        if difference < 0.0 {
            let normalized = GeneralUtils::normalizeFromLog10(likelihoods)?;
            Ok(pxfm::f_log10(1.0 - normalized[chosen as usize]))
        } else {
            Ok(-difference)
        }
    }
    // Only the public array accessor needs an owned PL vector. String,
    // equality and hash code consume the scaled values directly.
    #[inline]
    fn GLsToPLs(values: &[f64]) -> impl ExactSizeIterator<Item = i32> + '_ {
        let mut maximum = f64::NEG_INFINITY;
        for &x in values {
            // Java Math.max propagates NaN, so one NaN zeroes every PL.
            if x.is_nan() {
                maximum = x;
                break;
            }
            maximum = maximum.max(x);
        }
        values.iter().map(move |&v| {
            // Scaled values are nonnegative or NaN. The saturating cast
            // caps them at MAX_PL and maps NaN to Java Math.round's zero.
            (-10.0 * (v - maximum)).round() as i32
        })
    }
    pub(crate) fn calcNumLikelihoods(numAlleles: i32, ploidy: i32) -> Result<i32, Error> {
        let n = numAlleles.wrapping_add(ploidy).wrapping_sub(1);
        let count = BinomialCoefficientUtil::binomialCoefficient(n, ploidy)?;
        i32::try_from(count).map_err(|_| Error::Arithmetic(Some("integer overflow".into())))
    }
    pub fn numLikelihoods(numAlleles: i32, ploidy: i32) -> Result<i32, Error> {
        static CACHE: LazyLock<GenotypeNumLikelihoodsCache> =
            LazyLock::new(GenotypeNumLikelihoodsCache::new);
        CACHE.get(numAlleles, ploidy)
    }
    pub const fn calculatePLindex(allele1Index: i32, allele2Index: i32) -> i32 {
        let product = allele2Index.wrapping_mul(allele2Index.wrapping_add(1));
        (product / 2).wrapping_add(allele1Index)
    }

    pub fn getAllelePair(PLindex: i32) -> Result<GenotypeLikelihoodsAllelePair, Error> {
        const MAX: i32 = GenotypeLikelihoods::MAX_DIPLOID_ALT_ALLELES_THAT_CAN_BE_GENOTYPED;
        const SIZE: usize = GenotypeLikelihoods::calculatePLindex(MAX, MAX) as usize + 1;
        static PAIRS: [GenotypeLikelihoodsAllelePair; SIZE] = {
            let mut result = [GenotypeLikelihoodsAllelePair::new(0, 0); SIZE];
            let mut i = 0;
            let mut b = 0;
            while b <= MAX {
                let mut a = 0;
                while a <= b {
                    result[i] = GenotypeLikelihoodsAllelePair::new(a, b);
                    a += 1;
                    i += 1;
                }
                b += 1;
            }
            result
        };
        PAIRS.get(PLindex as usize).copied().ok_or_else(|| {
            let reason = if PLindex < 0 {
                "negative".into()
            } else {
                format!("more than {}", SIZE - 1)
            };
            Error::IllegalState(format!("The PL index {PLindex} cannot be  {reason}"))
        })
    }
    #[deprecated(note = "No-op in HTSJDK 5.0.0")]
    pub fn initializeAnyploidPLIndexToAlleleIndices(_altAlleles: i32, _ploidy: i32) {}

    /// Recover alleles in VCF genotype order. For a sorted allele vector
    /// `a[1..=p]`, its index is the sum of `C(a[j]+j-1, j)`. Inverting this
    /// expression from right to left avoids retaining every smaller vector.
    pub fn getAlleles(PLindex: i32, ploidy: i32) -> Result<Vec<i32>, Error> {
        if PLindex < 0 {
            return Err(Error::IllegalState(format!(
                "The PL index {PLindex} cannot be negative"
            )));
        }
        if ploidy <= 0 {
            return Err(Error::IllegalState(format!(
                "The ploidy {ploidy} must be greater than zero"
            )));
        }
        if ploidy == 2 {
            let pair = Self::getAllelePair(PLindex)?;
            return Ok(vec![pair.alleleIndex1, pair.alleleIndex2]);
        }
        let mut result = vec![0; ploidy as usize];
        let mut remainder = i64::from(PLindex);
        let mut bound = remainder;
        for j in (1..=i64::from(ploidy)).rev() {
            if remainder == 0 {
                break;
            }
            let mut low = 0;
            let mut high = bound.min(remainder);
            while low < high {
                let candidate = (low + high + 1) / 2;
                if rank(candidate, j, remainder) <= remainder {
                    low = candidate;
                } else {
                    high = candidate - 1;
                }
            }
            result[j as usize - 1] = low as i32;
            remainder -= rank(low, j, remainder);
            bound = low;
        }
        Ok(result)
    }

    #[deprecated(note = "Use getAllelePair with VCF ordering")]
    pub fn getAllelePairUsingDeprecatedOrdering(
        PLindex: i32,
    ) -> Result<GenotypeLikelihoodsAllelePair, Error> {
        let converted = Self::PLindexConversion
            .get(PLindex as usize)
            .ok_or_else(|| Error::array(PLindex, Self::PLindexConversion.len()))?;
        Self::getAllelePair(*converted)
    }
    #[deprecated(note = "Use getPLIndicesOfAlleles")]
    pub const fn getPLIndecesOfAlleles(allele1Index: i32, allele2Index: i32) -> [i32; 3] {
        Self::getPLIndicesOfAlleles(allele1Index, allele2Index)
    }
    pub const fn getPLIndicesOfAlleles(allele1Index: i32, allele2Index: i32) -> [i32; 3] {
        [
            Self::calculatePLindex(allele1Index, allele1Index),
            Self::calculatePLindex(allele1Index, allele2Index),
            Self::calculatePLindex(allele2Index, allele2Index),
        ]
    }
}

// Every intermediate product fits in i64 because the previous count is
// bounded by an i32 PL index and a+j-1 is below 2^32.
fn rank(a: i64, j: i64, limit: i64) -> i64 {
    if a == 0 {
        return 0;
    }
    let n = a + j - 1;
    let k = j.min(a - 1);
    let mut count = 1;
    for i in 1..=k {
        count = count * (n - k + i) / i;
        if count > limit {
            break;
        }
    }
    count
}

// Java split(",") drops trailing empty fields, except on the empty string.
fn fields(raw: &str) -> impl Iterator<Item = &str> {
    let trimmed = raw.trim_end_matches(',');
    trimmed
        .split(',')
        .filter(move |_| raw.is_empty() || !trimmed.is_empty())
}

// VCFUtils.parseVcfDouble extends Double.parseDouble to recognize alternate
// spellings of Inf and NaN. Metrics-specific question marks are invalid here.
pub(super) fn parse_vcf_double(value: &str) -> Result<f64, Error> {
    let unsigned = value.strip_prefix(['+', '-']).unwrap_or(value);
    if unsigned.eq_ignore_ascii_case("nan") {
        return Ok(f64::NAN);
    }
    if unsigned.eq_ignore_ascii_case("inf") || unsigned.eq_ignore_ascii_case("infinity") {
        return Ok(if value.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    let token = value.trim_matches(|c: char| c <= ' ');
    if matches!(token, "?" | "-?") {
        return Err(Error::NumberFormat(format!(
            "For input string: \"{token}\""
        )));
    }
    FormatUtil::new()
        .parseDouble(token)
        .map_err(Error::NumberFormat)
}
