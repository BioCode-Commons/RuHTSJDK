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

//! Allele frequencies, chromosome counts, site transformations and metadata.
//! The native expression profile for variant predicates is deliberately bounded.
//! See docs/JEXL.md for the input contract and the unsupported language features.
#![allow(non_snake_case)]

use super::{
    Allele, Genotype, VariantAttribute as Value, VariantAttributes, VariantContext,
    VariantContextBuilder, VariantContextError as Error,
};
use super::{GenotypeJEXLContext, JEXLMap, JexlMissingValueTreatment, VariantJEXLContext};
use crate::htsjdk::{
    samtools::java_string_hash_order,
    tribble::TribbleException,
    variant::vcf::{VCFCompoundHeaderLine, VCFConstants as C, VCFHeader},
};
use std::collections::{HashMap, HashSet};
use std::fmt;

/// The adapter must propagate errors. Only MissingValue is subject to a missing-value policy.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExpressionError {
    LengthMismatch {
        names: Vec<String>,
        expressions: Vec<String>,
    },
    UnsupportedExpression {
        name: String,
        offset: usize,
    },
    MissingValue,
    NonFiniteQual,
    NullKey,
    /// Null arrays, entries or constructor arguments rejected by HTSJDK.
    InvalidArgument(String),
    /// Java list and map overloads dereference their arguments directly.
    NullPointer(&'static str),
    UnsupportedMapOperation(&'static str),
    /// A reached record attribute is outside the signed integer profile.
    UnsupportedValue {
        field: &'static str,
    },
}

impl fmt::Display for ExpressionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LengthMismatch { names, expressions } => write!(f,
                "Inconsistent number of provided filter names and expressions: names=[{}] exps=[{}]",
                names.join(", "), expressions.join(", ")),
            Self::UnsupportedExpression { name, offset } =>
                write!(f, "Unsupported or invalid expression for {name} at byte {offset}"),
            Self::NullKey => f.write_str("Query key is null"),
            Self::InvalidArgument(message) => f.write_str(message),
            Self::NullPointer(message) => f.write_str(message),
            Self::UnsupportedMapOperation(op) => write!(f, "{op}() not supported on a JEXLMap"),
            Self::MissingValue => f.write_str(
                "Jexl Expression couldn't be evaluated because there was a missing value."),
            Self::NonFiniteQual => f.write_str("Non-finite QUAL is outside the numeric profile"),
            Self::UnsupportedValue { field } => write!(f, "Unsupported numeric value for {field}"),
        }
    }
}

impl std::error::Error for ExpressionError {}

/// An immutable, reusable predicate. The source is retained for headers and diagnostics.
#[derive(Debug)]
pub struct JexlVCMatchExp {
    name: String,
    source: String,
    predicate: Predicate,
}

impl JexlVCMatchExp {
    /// Construct a named expression, compiling its source with the same
    /// bounded grammar as the collection overloads.
    pub fn new<'a>(
        name: impl Into<Option<&'a str>>,
        expression: impl Into<Option<&'a str>>,
    ) -> Result<Self, ExpressionError> {
        let name = name.into().ok_or_else(|| {
            ExpressionError::InvalidArgument("Cannot create JexlVCMatchExp with null name.".into())
        })?;
        let source = expression.into().ok_or_else(|| {
            ExpressionError::InvalidArgument(
                "Cannot create JexlVCMatchExp with null expression.".into(),
            )
        })?;
        let mut parser = Parser { rest: source };
        let predicate = parser
            .disjunction(0)
            .filter(|_| parser.rest.is_empty())
            .ok_or_else(|| ExpressionError::UnsupportedExpression {
                name: name.to_owned(),
                offset: source.len() - parser.rest.len(),
            })?;
        Ok(Self {
            name: name.to_owned(),
            source: source.to_owned(),
            predicate,
        })
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn source(&self) -> &str {
        &self.source
    }
}

pub struct VariantContextUtils;

impl VariantContextUtils {
    /// Resolve duplicates before parsing and preserve the first position
    /// of each name. Use [Self::initializeMatchExpsFromArrays] for Java's
    /// HashMap iteration order, including hash collisions and table growth.
    pub fn initializeMatchExps(
        names: &[&str],
        expressions: &[&str],
    ) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
        if names.len() != expressions.len() {
            return Err(ExpressionError::LengthMismatch {
                names: names.iter().map(|&s| s.to_owned()).collect(),
                expressions: expressions.iter().map(|&s| s.to_owned()).collect(),
            });
        }
        let mut slots = HashMap::new();
        let mut entries = Vec::new();
        for (&name, &source) in names.iter().zip(expressions) {
            let index = *slots.entry(name).or_insert_with(|| {
                entries.push((name, source));
                entries.len() - 1
            });
            entries[index].1 = source;
        }
        Self::initializeMatchExpsFromMap(entries)
    }

    /// Array overload with JDK String hash iteration order. A repeated
    /// name keeps its first slot and its last expression.
    pub fn initializeMatchExpsFromArrays(
        names: &[impl AsRef<str>],
        expressions: &[impl AsRef<str>],
    ) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
        let names: Vec<_> = names.iter().map(|s| Some(s.as_ref())).collect();
        let expressions: Vec<_> = expressions.iter().map(|s| Some(s.as_ref())).collect();
        Self::initializeMatchExpsFromOptionalArrays(Some(&names), Some(&expressions))
    }

    /// The Java List overload converts to arrays and uses the same ordering.
    pub fn initializeMatchExpsFromLists(
        names: &[impl AsRef<str>],
        expressions: &[impl AsRef<str>],
    ) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
        Self::initializeMatchExpsFromArrays(names, expressions)
    }

    pub fn initializeMatchExpsFromOptionalLists(
        names: Option<&[Option<&str>]>,
        expressions: Option<&[Option<&str>]>,
    ) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
        if names.is_none() {
            return Err(ExpressionError::NullPointer(
                r#"Cannot invoke "java.util.List.size()" because "names" is null"#,
            ));
        }
        if expressions.is_none() {
            return Err(ExpressionError::NullPointer(
                r#"Cannot invoke "java.util.List.size()" because "exps" is null"#,
            ));
        }
        Self::initializeMatchExpsFromOptionalArrays(names, expressions)
    }

    pub fn initializeMatchExpsFromOptionalArrays(
        names: Option<&[Option<&str>]>,
        expressions: Option<&[Option<&str>]>,
    ) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
        fn strings(items: &[Option<&str>]) -> Vec<String> {
            items
                .iter()
                .map(|v| v.unwrap_or("null").to_owned())
                .collect()
        }
        fn display(items: Option<&[Option<&str>]>) -> String {
            items.map_or_else(|| "null".into(), |v| format!("[{}]", strings(v).join(", ")))
        }
        let (Some(names), Some(expressions)) = (names, expressions) else {
            return Err(ExpressionError::InvalidArgument(format!(
                "BUG: neither names nor exps can be null: names {} exps={}",
                display(names),
                display(expressions)
            )));
        };
        if names.len() != expressions.len() {
            return Err(ExpressionError::LengthMismatch {
                names: strings(names),
                expressions: strings(expressions),
            });
        }
        let mut slots = HashMap::new();
        let mut keys = Vec::new();
        let mut values = Vec::new();
        for (&name, &source) in names.iter().zip(expressions) {
            let i = *slots.entry(name).or_insert_with(|| {
                keys.push(name);
                values.push(source);
                keys.len() - 1
            });
            values[i] = source;
        }
        java_string_hash_order(&keys)
            .into_iter()
            .map(|i| Self::compile_entry(keys[i], values[i]))
            .collect()
    }

    /// Map overload. Supply the map's entries in the reference iteration
    /// order. In particular, ordered input maps retain their own order.
    pub fn initializeMatchExpsFromMap<N: AsRef<str>, S: AsRef<str>>(
        entries: impl IntoIterator<Item = (N, S)>,
    ) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
        entries
            .into_iter()
            .map(|(name, source)| JexlVCMatchExp::new(name.as_ref(), source.as_ref()))
            .collect()
    }

    pub fn initializeMatchExpsFromOptionalMap(
        entries: Option<&[(Option<&str>, Option<&str>)]>,
    ) -> Result<Vec<JexlVCMatchExp>, ExpressionError> {
        let entries = entries.ok_or(ExpressionError::NullPointer(
            r#"Cannot invoke "java.util.Map.entrySet()" because "names_and_exps" is null"#,
        ))?;
        entries
            .iter()
            .map(|&(name, source)| Self::compile_entry(name, source))
            .collect()
    }

    fn compile_entry(
        name: Option<&str>,
        source: Option<&str>,
    ) -> Result<JexlVCMatchExp, ExpressionError> {
        if name.is_none() || source.is_none() {
            return Err(ExpressionError::InvalidArgument(format!(
                "Cannot create null expressions : {} {}",
                name.unwrap_or("null"),
                source.unwrap_or("null"),
            )));
        }
        JexlVCMatchExp::new(name, source)
    }

    /// Java match(vc, expression), with the default missing-value policy.
    pub fn matchSite<'a>(
        site: impl Into<Option<&'a VariantContext>>,
        expression: &JexlVCMatchExp,
    ) -> Result<bool, ExpressionError> {
        Self::matchGenotype(site, None, expression)
    }

    /// Java match(vc, genotype, expression).
    pub fn matchGenotype<'a>(
        site: impl Into<Option<&'a VariantContext>>,
        genotype: impl Into<Option<&'a Genotype>>,
        expression: &JexlVCMatchExp,
    ) -> Result<bool, ExpressionError> {
        let policy = JEXLMap::DEFAULT_MISSING_VALUE_TREATMENT;
        match site.into() {
            Some(record) => Self::matchRecord(record, genotype.into(), expression, policy),
            None => policy.getMissingValueOrExplode(),
        }
    }

    /// Java match(vc, expressions). The result borrows its compiled keys.
    pub fn matchSiteExpressions<'a>(
        site: impl Into<Option<&'a VariantContext>>,
        expressions: &'a [JexlVCMatchExp],
    ) -> JEXLMap<'a> {
        Self::matchGenotypeExpressions(site, None, expressions)
    }

    /// Java match(vc, genotype, expressions).
    pub fn matchGenotypeExpressions<'a>(
        site: impl Into<Option<&'a VariantContext>>,
        genotype: impl Into<Option<&'a Genotype>>,
        expressions: &'a [JexlVCMatchExp],
    ) -> JEXLMap<'a> {
        Self::matchRecordExpressions(
            site,
            genotype,
            expressions,
            JEXLMap::DEFAULT_MISSING_VALUE_TREATMENT,
        )
    }

    /// The explicit-policy collection overload returns a lazy map. Only a
    /// reached missing field uses the supplied policy, even during values().
    pub fn matchRecordExpressions<'a>(
        site: impl Into<Option<&'a VariantContext>>,
        genotype: impl Into<Option<&'a Genotype>>,
        expressions: &'a [JexlVCMatchExp],
        policy: JexlMissingValueTreatment,
    ) -> JEXLMap<'a> {
        JEXLMap::forRecord(expressions, site, genotype.into(), policy)
    }

    /// Java match(VariantContext, Genotype, JexlVCMatchExp, JexlMissingValueTreatment).
    /// Omit the genotype for site scope. Apply the policy only to a reached missing field.
    pub fn r#match(
        site: &VariantJEXLContext,
        genotype: Option<&GenotypeJEXLContext>,
        expression: &JexlVCMatchExp,
        policy: JexlMissingValueTreatment,
    ) -> Result<bool, ExpressionError> {
        Self::evaluate(expression, policy, |field| site.get(genotype, field))
    }

    /// Evaluate directly on the current variant and optional sample, including
    /// the upstream attribute and filter precedence. Unlike a precomputed
    /// projection, this reads values only in branches that are reached.
    ///
    /// INFO and extended FORMAT values must be signed 32-bit integers or
    /// decimal strings in that range. Missing variables use the supplied
    /// policy. Incompatible values and non-finite site QUAL are errors.
    pub fn matchRecord(
        site: &VariantContext,
        genotype: Option<&Genotype>,
        expression: &JexlVCMatchExp,
        policy: JexlMissingValueTreatment,
    ) -> Result<bool, ExpressionError> {
        Self::evaluate(expression, policy, |field| {
            VariantJEXLContext::record_value(site, genotype, field)
        })
    }

    fn evaluate(
        expression: &JexlVCMatchExp,
        policy: JexlMissingValueTreatment,
        lookup: impl Fn(Field) -> Result<f64, ExpressionError>,
    ) -> Result<bool, ExpressionError> {
        match expression.predicate.evaluate(&lookup) {
            Err(ExpressionError::MissingValue) => policy.getMissingValueOrExplode(),
            result => result,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Field {
    Pos,
    Qual,
    NAlleles,
    DP,
    GQ,
}

impl Field {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Pos => "POS",
            Self::Qual => "QUAL",
            Self::NAlleles => "N_ALLELES",
            Self::DP => "DP",
            Self::GQ => "GQ",
        }
    }
}

#[derive(Debug)]
enum Comparison {
    Eq,
    Ne,
    Ge,
    Le,
    Gt,
    Lt,
}

#[derive(Debug)]
enum Predicate {
    Compare(Field, Comparison, i32),
    Not(Box<Self>),
    All(Vec<Self>),
    Any(Vec<Self>),
}

impl Predicate {
    fn evaluate(
        &self,
        lookup: &impl Fn(Field) -> Result<f64, ExpressionError>,
    ) -> Result<bool, ExpressionError> {
        match self {
            Self::Compare(field, op, bound) => {
                let left = lookup(*field)?;
                let right = f64::from(*bound);
                Ok(match op {
                    Comparison::Eq => left == right,
                    Comparison::Ne => left != right,
                    Comparison::Ge => left >= right,
                    Comparison::Le => left <= right,
                    Comparison::Gt => left > right,
                    Comparison::Lt => left < right,
                })
            }
            Self::Not(pred) => Ok(!pred.evaluate(lookup)?),
            Self::All(terms) => {
                for term in terms {
                    if !term.evaluate(lookup)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Self::Any(terms) => {
                for term in terms {
                    if term.evaluate(lookup)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        }
    }
}

struct Parser<'a> {
    rest: &'a str,
}

impl Parser<'_> {
    fn take(&mut self, token: &str) -> bool {
        self.rest = self
            .rest
            .trim_start_matches(|c: char| c.is_ascii_whitespace());
        if let Some(tail) = self.rest.strip_prefix(token) {
            self.rest = tail;
            true
        } else {
            false
        }
    }

    fn disjunction(&mut self, depth: usize) -> Option<Predicate> {
        let first = self.conjunction(depth)?;
        if !self.take("||") {
            return Some(first);
        }
        let mut terms = vec![first];
        loop {
            terms.push(self.conjunction(depth)?);
            if !self.take("||") {
                return Some(Predicate::Any(terms));
            }
        }
    }

    fn conjunction(&mut self, depth: usize) -> Option<Predicate> {
        let first = self.term(depth)?;
        if !self.take("&&") {
            return Some(first);
        }
        let mut terms = vec![first];
        loop {
            terms.push(self.term(depth)?);
            if !self.take("&&") {
                return Some(Predicate::All(terms));
            }
        }
    }

    fn term(&mut self, depth: usize) -> Option<Predicate> {
        let negate = self.take("!");
        if self.take("(") {
            if depth >= 64 {
                return None;
            }
            let pred = self.disjunction(depth + 1)?;
            if !self.take(")") {
                return None;
            }
            return Some(if negate {
                Predicate::Not(Box::new(pred))
            } else {
                pred
            });
        }
        if negate {
            return None;
        }
        let field = [
            ("POS", Field::Pos),
            ("QUAL", Field::Qual),
            ("N_ALLELES", Field::NAlleles),
            ("DP", Field::DP),
            ("GQ", Field::GQ),
        ]
        .into_iter()
        .find(|(key, _)| self.take(key))?
        .1;
        let op = [
            ("==", Comparison::Eq),
            ("!=", Comparison::Ne),
            (">=", Comparison::Ge),
            ("<=", Comparison::Le),
            (">", Comparison::Gt),
            ("<", Comparison::Lt),
        ]
        .into_iter()
        .find(|(token, _)| self.take(token))?
        .1;
        let negative = self.take("-");
        let count = self.rest.bytes().take_while(u8::is_ascii_digit).count();
        let (digits, rest) = self.rest.split_at(count);
        // Leading zeroes can denote octal in the upstream language.
        if count == 0 || (count > 1 && digits.starts_with('0')) {
            return None;
        }
        let absolute: i64 = digits.parse().ok()?;
        let bound = i32::try_from(if negative { -absolute } else { absolute }).ok()?;
        self.rest = rest;
        Some(Predicate::Compare(field, op, bound))
    }
}

impl VariantContextUtils {
    /// HTSJDK looks in FORMAT before INFO even when decoding INFO.
    pub fn getMetaDataForField<'a>(
        header: &'a VCFHeader,
        field: &str,
    ) -> Result<&'a VCFCompoundHeaderLine, Error> {
        if let Some(line) = header.getFormatHeaderLine(field) {
            return Ok(line);
        }
        if let Some(line) = header.getInfoHeaderLine(field) {
            return Ok(line);
        }
        Err(TribbleException::new(format!(
            "Fully decoding VariantContext requires header line for all fields, but none was found for {field}")).into())
    }
}

impl VariantContextUtils {
    pub fn computeEndFromAlleles(
        alleles: &[Allele],
        start: i32,
        endForSymbolicAlleles: i32,
    ) -> Result<i32, Error> {
        let reference = alleles.first().ok_or_else(|| Error::bounds(0, 0))?;
        if reference.isNonReference() {
            return Err(Error::state(
                "computeEndFromAlleles requires first allele to be reference",
            ));
        }
        if VariantContext::hasSymbolicAllelesIn(alleles) {
            if endForSymbolicAlleles == -1 {
                return Err(Error::state(
                "computeEndFromAlleles found a symbolic allele but endForSymbolicAlleles was provided"));
            }
            Ok(endForSymbolicAlleles)
        } else {
            Ok(start.wrapping_add(reference.length().saturating_sub(1).max(0)))
        }
    }
}
impl VariantContextUtils {
    pub fn calculateAltAlleleFrequency(vc: &VariantContext) -> Result<f64, Error> {
        if !vc.hasAttribute(C::ALLELE_NUMBER_KEY) || !vc.hasAttribute(C::ALLELE_COUNT_KEY) {
            return Err(Error::new("java.lang.AssertionError",format!(
                "Cannot compute the provided variant's alt allele frequency because it does not have both AN and AC annotations: {}",vc.toString()?)));
        }
        let ac = f64::from(vc.getAttributeAsInt(C::ALLELE_COUNT_KEY, 0)?);
        let an = f64::from(vc.getAttributeAsInt(C::ALLELE_NUMBER_KEY, 0)?);
        let frequency = ac / an;
        // Both Java comparisons are false for 0/0.
        if !frequency.is_nan() && !(0.0..=1.0).contains(&frequency) {
            return Err(Error::new(
                "java.lang.AssertionError",
                format!(
                    "Expected a minor allele frequency in the range [0, 1], but got {}. vc={}",
                    Value::Double(frequency),
                    vc.toString()?
                ),
            ));
        }
        Ok(frequency)
    }
    pub fn calculateChromosomeCounts<'a>(
        vc: &VariantContext,
        attributes: &'a mut VariantAttributes,
        removeStaleValues: bool,
    ) -> Result<&'a mut VariantAttributes, Error> {
        Self::calculateChromosomeCountsWithFounders(
            vc,
            attributes,
            removeStaleValues,
            &HashSet::new(),
        )
    }
    /// AC and AN count all unfiltered samples. Only AF is restricted to the
    /// supplied founders. An empty founder set includes all samples.
    pub fn calculateChromosomeCountsWithFounders<'a, 'b>(
        vc: &VariantContext,
        attributes: &'a mut VariantAttributes,
        removeStaleValues: bool,
        founderIds: impl Into<Option<&'b HashSet<String>>>,
    ) -> Result<&'a mut VariantAttributes, Error> {
        let an = vc.getCalledChrCount()?;
        if an == 0 && removeStaleValues {
            for key in [
                C::ALLELE_COUNT_KEY,
                C::ALLELE_FREQUENCY_KEY,
                C::ALLELE_NUMBER_KEY,
            ] {
                attributes.remove(key);
            }
            return Ok(attributes);
        }
        if !vc.hasGenotypes() {
            return Ok(attributes);
        }
        attributes.insert(C::ALLELE_NUMBER_KEY.into(), Value::Integer(an));
        let alternates = vc.getAlternateAlleles();
        if alternates.is_empty() {
            attributes.remove(C::ALLELE_COUNT_KEY);
            attributes.remove(C::ALLELE_FREQUENCY_KEY);
            return Ok(attributes);
        }
        // HTSJDK's Set overload dereferences a null founder argument here.
        let founders = founderIds.into().ok_or_else(|| {
            Error::null("Cannot invoke \"java.util.Set.isEmpty()\" because \"sampleIds\" is null")
        })?;
        let total = f64::from(vc.getCalledChrCountForSamples(founders)?);
        let mut counts = Vec::with_capacity(alternates.len());
        let mut frequencies = Vec::with_capacity(alternates.len());
        for allele in alternates {
            let n = vc.getCalledChrCountForAlleleAndSamples(allele, founders)?;
            counts.push(Value::Integer(vc.getCalledChrCountForAllele(allele)?));
            frequencies.push(Value::Double(if an == 0 {
                0.0
            } else {
                f64::from(n) / total
            }));
        }
        let collapse = |mut values: Vec<Value>| {
            if values.len() == 1 {
                values.remove(0)
            } else {
                Value::List(values)
            }
        };
        attributes.insert(C::ALLELE_COUNT_KEY.into(), collapse(counts));
        attributes.insert(C::ALLELE_FREQUENCY_KEY.into(), collapse(frequencies));
        Ok(attributes)
    }
    pub fn calculateChromosomeCountsForBuilder(
        builder: &mut VariantContextBuilder,
        removeStaleValues: bool,
    ) -> Result<(), Error> {
        Self::calculateChromosomeCountsForBuilderWithFounders(
            builder,
            removeStaleValues,
            &HashSet::new(),
        )
    }
    pub fn calculateChromosomeCountsForBuilderWithFounders<'a>(
        builder: &mut VariantContextBuilder,
        removeStaleValues: bool,
        founderIds: impl Into<Option<&'a HashSet<String>>>,
    ) -> Result<(), Error> {
        let vc = builder.make()?;
        let mut attributes = vc.getAttributes().clone();
        Self::calculateChromosomeCountsWithFounders(
            &vc,
            &mut attributes,
            removeStaleValues,
            founderIds,
        )?;
        builder.attributes(&attributes);
        Ok(())
    }
    pub fn isTransition(vc: &VariantContext) -> Result<bool, Error> {
        // The reference byte is read before type checks in HTSJDK.
        let first = |allele: &Allele| {
            allele.getBases().first().copied().ok_or_else(|| {
                Error::new(
                    "java.lang.ArrayIndexOutOfBoundsException",
                    "Index 0 out of bounds for length 0",
                )
            })
        };
        let reference = first(vc.getReference())?;
        if !vc.isVariant() {
            return Err(Error::argument(format!(
                "Variant context is monomorphic: {}",
                vc.toString()?
            )));
        }
        if !vc.isSNP() {
            return Err(Error::argument(format!(
                "Variant context is not a SNP: {}",
                vc.toString()?
            )));
        }
        if !vc.isBiallelic() {
            return Err(Error::argument(format!(
                "Expected exactly 1 alternative Allele. Found: {}",
                vc.getAlternateAlleles().len()
            )));
        }
        let alt = first(&vc.getAlternateAlleles()[0])?;
        Ok(matches!(
            (reference, alt),
            (b'A', b'G') | (b'G', b'A') | (b'C', b'T') | (b'T', b'C')
        ))
    }
    pub fn sitesOnlyVariantContext(vc: &VariantContext) -> Result<VariantContext, Error> {
        VariantContextBuilder::fromVariant(vc).noGenotypes().make()
    }
    pub fn sitesOnlyVariantContexts<'a>(
        vcs: impl IntoIterator<Item = &'a VariantContext>,
    ) -> Result<Vec<VariantContext>, Error> {
        vcs.into_iter().map(Self::sitesOnlyVariantContext).collect()
    }
    pub fn getSize(vc: &VariantContext) -> i32 {
        vc.getEnd().wrapping_sub(vc.getStart()).wrapping_add(1)
    }
    pub fn genotypeNames<'a>(
        genotypes: impl IntoIterator<Item = &'a Genotype>,
    ) -> HashSet<Option<&'a str>> {
        genotypes.into_iter().map(Genotype::getSampleName).collect()
    }
}
