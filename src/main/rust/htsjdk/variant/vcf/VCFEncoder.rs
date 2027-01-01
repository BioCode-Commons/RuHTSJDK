//! Encode one VCF line at a time, without a line terminator.
//!
//! The Appendable overload accepts a Rust text sink. The returned strings
//! contain characters. File writers must apply VCF_CHARSET at the byte boundary.
#![allow(non_snake_case)]
use super::{VCFConstants as C, VCFHeader};
use crate::htsjdk::{
    samtools::util::JavaComparable,
    tribble::util::ParsingUtils,
    variant::variantcontext::{
        writer::IntGenotypeFieldAccessors, Allele, Genotype, GenotypeBuilder, GenotypeError,
        VariantAttribute as Value, VariantAttributes, VariantContext, VariantContextError,
    },
};
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    sync::{Arc, OnceLock},
};

// The shortest round-trip decimal differs from the exact binary64 by at
// most one ulp. After scaling to at most 10^12, that plus arithmetic rounding
// contributes less than 0.001. Always use decimal digits at a possible tie.
fn direct_vcf_decimal(value: f64, output: &mut String) -> Option<()> {
    // Use the signed comparison in Java's formatVCFDouble. All negative
    // values above the near-zero cutoff use scientific notation.
    let scientific = value < 0.01;
    let decimal = if value < 1.0 { 1000 } else { 100 };
    let (scaled, mut exponent) = if scientific {
        const POWERS: [f64; 41] = [
            1e-20, 1e-19, 1e-18, 1e-17, 1e-16, 1e-15, 1e-14, 1e-13, 1e-12, 1e-11, 1e-10, 1e-9,
            1e-8, 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2, 1e-1, 1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7,
            1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20,
        ];
        let magnitude = value.abs();
        // The ordinary formatter returns exactly this literal below
        // the cutoff, including both signs of zero.
        if magnitude < 1e-20 {
            output.push_str("0.00");
            return Some(());
        }
        if magnitude >= 1e20 {
            return None;
        }
        let i = POWERS.partition_point(|p| *p <= magnitude) - 1;
        (magnitude / POWERS[i] * 1000.0, i as i32 - 20)
    } else {
        (value * decimal as f64, 0)
    };
    if !(1.0..=1e12).contains(&scaled) {
        return None;
    }
    let lower = scaled as u64;
    let fraction = scaled - lower as f64;
    if (fraction - 0.5).abs() <= 0.001 {
        return None;
    }
    let mut rounded = lower + u64::from(fraction > 0.5);
    output.reserve(16);
    let digit = |x: u64| char::from(b'0' + (x % 10) as u8);
    if scientific {
        if rounded == 10000 {
            rounded = 1000;
            exponent += 1;
        }
        if value.is_sign_negative() {
            output.push('-');
        }
        output.push(digit(rounded / 1000));
        output.push('.');
    } else {
        let whole = rounded / decimal;
        if whole < 100 {
            // Common INFO values fit in one or two digits. The carry
            // decision has already been made before reaching this branch.
            if whole >= 10 {
                output.push(digit(whole / 10));
            }
            output.push(digit(whole));
        } else {
            use std::fmt::Write;
            write!(output, "{whole}").expect("writing a string");
        }
        output.push('.');
    }
    if decimal == 1000 {
        output.push(digit(rounded / 100));
    }
    output.push(digit(rounded / 10));
    output.push(digit(rounded));
    if scientific {
        output.push('e');
        output.push(if exponent < 0 { '-' } else { '+' });
        let exponent = u64::from(exponent.unsigned_abs());
        output.push(digit(exponent / 10));
        output.push(digit(exponent));
    }
    Some(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFEncoderError {
    class: String,
    message: Option<String>,
}

use VCFEncoderError as Error;
impl Error {
    fn new(class: &str, message: impl Into<String>) -> Self {
        Self {
            class: class.into(),
            message: Some(message.into()),
        }
    }
    fn null(message: &str) -> Self {
        Self::new("java.lang.NullPointerException", message)
    }
    fn state(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalStateException", message)
    }
    pub fn className(&self) -> &str {
        &self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

impl From<VariantContextError> for Error {
    fn from(e: VariantContextError) -> Self {
        Self {
            class: e.className().into(),
            message: e.getMessage().map(str::to_owned),
        }
    }
}
impl From<GenotypeError> for Error {
    fn from(e: GenotypeError) -> Self {
        Self::new(e.className(), e.getMessage())
    }
}
impl From<fmt::Error> for Error {
    fn from(e: fmt::Error) -> Self {
        Self::new("java.io.IOException", e.to_string())
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.className()))
    }
}
impl std::error::Error for Error {}

// The header owns immutable declarations while a shared encoder holds it.
type InfoPlan = Arc<[(String, bool)]>;
type InfoEntry<'a> = (&'a str, bool, Cow<'a, str>);

#[derive(Clone)]
pub struct VCFEncoder {
    info_plan: OnceLock<InfoPlan>,
    header: Option<Arc<VCFHeader>>,
    allowMissingFieldsInHeader: bool,
    outputTrailingFormatFields: bool,
}

impl VCFEncoder {
    pub const VCF_CHARSET: &'static str = "ISO-8859-1";

    pub fn new(
        header: impl Into<Arc<VCFHeader>>,
        allowMissingFieldsInHeader: bool,
        outputTrailingFormatFields: bool,
    ) -> Self {
        Self {
            header: Some(header.into()),
            info_plan: OnceLock::new(),
            allowMissingFieldsInHeader,
            outputTrailingFormatFields,
        }
    }

    /// Nullable counterpart to the constructor for applications with an optional header.
    pub fn fromOptionalHeader(
        header: Option<Arc<VCFHeader>>,
        allowMissingFieldsInHeader: bool,
        outputTrailingFormatFields: bool,
    ) -> Result<Self, Error> {
        Ok(Self::new(
            header.ok_or_else(|| Error::null("The VCF header must not be null."))?,
            allowMissingFieldsInHeader,
            outputTrailingFormatFields,
        ))
    }
    pub fn setVCFHeader(&mut self, header: impl Into<Option<Arc<VCFHeader>>>) {
        self.header = header.into();
        self.info_plan.take();
    }
    pub fn getVCFHeader(&self) -> Option<&VCFHeader> {
        self.header.as_deref()
    }
    pub fn setAllowMissingFieldsInHeader(&mut self, allow: bool) {
        self.allowMissingFieldsInHeader = allow;
    }
    pub fn getAllowMissingFieldsInHeader(&self) -> bool {
        self.allowMissingFieldsInHeader
    }

    fn header(&self) -> Result<&VCFHeader, Error> {
        self.getVCFHeader().ok_or_else(|| {
            Error::null("The header field must be set on the VCFEncoder before encoding records.")
        })
    }
    pub fn encode(&self, context: &VariantContext) -> Result<String, Error> {
        let mut output = String::with_capacity(1000);
        self.write(&mut output, context)?;
        Ok(output)
    }

    /// Write fields as they become available so a failing validation leaves
    /// the same prefix on the sink as the Java Appendable overload.
    pub fn write<W: fmt::Write + ?Sized>(
        &self,
        output: &mut W,
        context: &VariantContext,
    ) -> Result<(), Error> {
        self.write_fields(output, context, false, Self::write_info)
    }

    pub(crate) fn write_record(
        &self,
        output: &mut String,
        context: &VariantContext,
    ) -> Result<(), Error> {
        self.write_fields(output, context, true, Self::write_buffered_info)
    }

    // A live byte buffer may change after this read. Borrow the exact
    // snapshot when valid and keep the Java decoder for malformed UTF-8.
    fn display_text(allele: &Allele) -> Cow<'_, str> {
        let bytes = allele.getDisplayBases();
        match std::str::from_utf8(bytes) {
            Ok(text) => Cow::Borrowed(text),
            Err(_) => Cow::Owned(crate::htsjdk::samtools::util::decode_utf8(bytes.to_vec())),
        }
    }

    fn write_fields<W: fmt::Write + ?Sized>(
        &self,
        output: &mut W,
        context: &VariantContext,
        buffered: bool,
        info: impl FnOnce(&Self, &VariantContext, &VCFHeader, &mut W) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let header = self.header()?;
        write!(
            output,
            "{}\t{}\t{}\t{}\t",
            context.getContig(),
            context.getStart(),
            context.getID(),
            Self::display_text(context.getReference())
        )?;
        if context.isVariant() {
            for (i, alt) in context.getAlternateAlleles().iter().enumerate() {
                if i > 0 {
                    output.write_char(',')?;
                }
                output.write_str(&Self::display_text(alt))?;
            }
        } else {
            output.write_str(C::EMPTY_ALTERNATE_ALLELE_FIELD)?;
        }
        output.write_char('\t')?;
        if context.hasLog10PError() {
            let qual = VariantContext::format_decimal(context.getPhredScaledQual(), 2);
            output.write_str(qual.strip_suffix(".00").unwrap_or(&qual))?;
        } else {
            output.write_str(C::MISSING_VALUE_v4)?;
        }
        output.write_char('\t')?;
        output.write_str(&self.filter_string(context, header)?)?;
        output.write_char('\t')?;
        info(self, context, header, output)?;

        let genotypes = context.getGenotypes();
        if genotypes.isLazyWithData() {
            if let Some(text) = genotypes.getUnparsedGenotypeData::<String>() {
                output.write_char('\t')?;
                output.write_str(&text)?;
                return Ok(());
            }
            if let Some(text) = genotypes.getUnparsedGenotypeData::<&'static str>() {
                output.write_char('\t')?;
                output.write_str(*text)?;
                return Ok(());
            }
        }
        if buffered && self.try_write_single_sample(output, context, header)? {
            return Ok(());
        }
        let keys = context.calcVCFGenotypeKeys(header)?;
        if !keys.is_empty() {
            for key in &keys {
                if !header.hasFormatLine(key) {
                    self.check_missing(context, key, "FORMAT")?;
                }
            }
            output.write_char('\t')?;
            output.write_str(&keys.join(C::GENOTYPE_FIELD_SEPARATOR))?;
            self.append_genotype_data(
                context,
                &Self::buildAlleleStrings(context),
                &keys,
                output,
                buffered,
            )?;
        }
        Ok(())
    }

    /// When VCFWriter owns the destination String, write a complete
    /// biallelic diploid genotype directly into it. Other Appendables may
    /// observe the exact sequence of write calls and stay on the general path.
    fn try_write_single_sample<W: fmt::Write + ?Sized>(
        &self,
        output: &mut W,
        vc: &VariantContext,
        header: &VCFHeader,
    ) -> Result<bool, Error> {
        let [sample] = header.getGenotypeSamples() else {
            return Ok(false);
        };
        if !vc.isBiallelic() || vc.getNSamples() != 1 {
            return Ok(false);
        }
        let [g] = vc
            .getGenotypes()
            .getGenotypes()
            .map_err(VariantContextError::from)?
        else {
            return Ok(false);
        };
        let ([a, b], Some([ad0, ad1]), Some([pl0, pl1, pl2])) =
            (g.getAlleles(), g.getAD(), g.getPL())
        else {
            return Ok(false);
        };
        if !g.hasDP()
            || !g.hasGQ()
            || g.isFiltered()
            || !g.isAvailable()
            || g.getSampleName() != Some(sample.as_str())
            || !g.withExtendedAttributes(|attrs| attrs.is_empty())
        {
            return Ok(false);
        }
        // Exactly the keys produced by calcVCFGenotypeKeys in this case.
        for key in [
            C::GENOTYPE_KEY,
            C::GENOTYPE_ALLELE_DEPTHS,
            C::DEPTH_KEY,
            C::GENOTYPE_QUALITY_KEY,
            C::GENOTYPE_PL_KEY,
        ] {
            if !header.hasFormatLine(key) {
                return Ok(false);
            }
        }
        let allele = |a: &Allele| {
            if a == vc.getReference() {
                Some('0')
            } else if a == &vc.getAlternateAlleles()[0] {
                Some('1')
            } else if a == &Allele::NO_CALL {
                Some('.')
            } else {
                None
            }
        };
        let (Some(a), Some(b)) = (allele(a), allele(b)) else {
            return Ok(false);
        };
        // Preserve the ordinary writer's ploidy cache and named lookup.
        vc.getMaxPloidy(2)?;
        if !vc
            .getGenotype(sample.as_str())?
            .is_some_and(|it| Arc::ptr_eq(it, g))
        {
            return Ok(false);
        }
        let phase = if g.isPhased() { C::PHASED } else { C::UNPHASED };
        let dp = g.getDP();
        let gq = g.getGQ().min(C::MAX_GENOTYPE_QUAL);
        write!(
            output,
            "\tGT:AD:DP:GQ:PL\t{a}{phase}{b}:{ad0},{ad1}:{dp}:{gq}:{pl0},{pl1},{pl2}"
        )?;
        Ok(true)
    }

    fn check_missing(&self, vc: &VariantContext, id: &str, field: &str) -> Result<(), Error> {
        if self.allowMissingFieldsInHeader {
            return Ok(());
        }
        Err(Error::state(format!("Key {id} found in VariantContext field {field} at {}:{} but this key isn't defined in the VCFHeader.  We require all VCFs to have complete VCF headers by default.", vc.getContig(), vc.getStart())))
    }

    fn filter_string(&self, vc: &VariantContext, header: &VCFHeader) -> Result<Cow<'static, str>, Error> {
        if !vc.isFiltered() {
            return Ok(if vc.filtersWereApplied() {
                C::PASSES_FILTERS_v4
            } else {
                C::UNFILTERED
            }
            .into());
        }
        let mut null = None;
        for (i, filter) in vc.filter_values().enumerate() {
            if let Some(name) = filter {
                if !header.hasFilterLine(name) {
                    self.check_missing(vc, name, "FILTER")?;
                }
            } else {
                self.check_missing(vc, "null", "FILTER")?;
                null = Some(i);
            }
        }
        // With missing header entries allowed, Java still fails when it
        // sorts or joins a null filter. Keep the already-written prefix.
        if let Some(index) = null {
            return Err(Error::null(if vc.filter_order.len() == 1 {
                r#"Cannot invoke "Object.toString()" because the return value of "java.util.Iterator.next()" is null"#
            } else if index == 0 {
                r#"Cannot read field "value" because "anotherString" is null"#
            } else if index > 2
                && !vc.filter_order[..index].windows(2).all(|pair| {
                    let descending = vc.filter_order[0].javaCompareTo(&vc.filter_order[1]) > 0;
                    (pair[0].javaCompareTo(&pair[1]) > 0) == descending
                })
            {
                // The initial ordered run ended before this entry, so the
                // short-array insertion sort is the first to encounter null.
                r#"Cannot invoke "java.lang.Comparable.compareTo(Object)" because "pivot" is null"#
            } else {
                r#"Cannot invoke "java.lang.Comparable.compareTo(Object)" because "a[runHi]" is null"#
            }));
        }
        let mut filters = vc.filter_order.clone();
        filters.sort_by(|a, b| a.javaCompareTo(b).cmp(&0));
        Ok(Cow::Owned(filters.join(";")))
    }

    // Dense records normally contain most of the same INFO keys. Visit
    // these in Java TreeMap order and borrow the original strings. Do not
    // touch the sink until all keys and values have been accounted for.
    fn sorted_info<'a>(
        &'a self,
        attrs: &VariantAttributes,
        header: &VCFHeader,
    ) -> Option<&'a [(String, bool)]> {
        let plan = self.info_plan.get_or_init(|| {
            let mut fields: Vec<_> = header
                .getInfoHeaderLines()
                .into_iter()
                .map(|line| {
                    let key = line.getID();
                    let flag = header
                        .getInfoHeaderLine(key)
                        .is_some_and(|h| h.isFixedCount() && h.getCount().ok() == Some(0));
                    (key.to_owned(), flag)
                })
                .collect();
            fields.sort_unstable_by(|(a, _), (b, _)| a.javaCompareTo(b).cmp(&0));
            fields.dedup_by(|a, b| a.0 == b.0);
            fields.into()
        });
        if attrs.len() > plan.len() || plan.len() > attrs.len().saturating_mul(2) {
            return None;
        }
        Some(plan.as_ref())
    }

    // VCFWriter owns a private String until the record is complete. Append
    // scalars directly and restore the previous prefix on an unknown key or
    // a failed conversion. Public Appendables keep their original write order.
    fn write_buffered_info(
        &self,
        vc: &VariantContext,
        header: &VCFHeader,
        output: &mut String,
    ) -> Result<(), Error> {
        let attrs = vc.getAttributes();
        if attrs.len() > 1 {
            if let Some(plan) = self.sorted_info(attrs, header) {
                let start = output.len();
                if Self::try_append_info(attrs, plan, output).is_some() {
                    return Ok(());
                }
                output.truncate(start);
            }
        }
        self.write_info(vc, header, output)
    }

    fn try_append_info(
        attrs: &VariantAttributes,
        plan: &[(String, bool)],
        output: &mut String,
    ) -> Option<()> {
        use std::fmt::Write;
        let start = output.len();
        let mut seen = 0;
        for (key, flag) in plan {
            let Some(value) = attrs.get(key) else { continue };
            // A zero-length key can leave the buffer unchanged for a flag.
            // Only the general formatter tracks such entries independently.
            if key.is_empty() {
                return None;
            }
            seen += 1;
            // A false first item in a list is a conversion error. It must
            // take the normal list path instead of suppressing the field.
            let value = match value {
                Value::List(items) => match items.as_slice() {
                    [one] if !matches!(one, Value::Boolean(false)) => one,
                    _ => value,
                },
                Value::Boolean(false) => continue,
                _ => value,
            };
            if output.len() > start {
                output.push(';');
            }
            output.push_str(key);
            let end_key = output.len();
            output.push('=');
            match value {
                Value::Null | Value::Missing => output.push_str(C::MISSING_VALUE_v4),
                Value::String(text) => output.push_str(text),
                Value::Integer(i) => write!(output, "{i}").ok()?,
                Value::Long(i) => write!(output, "{i}").ok()?,
                Value::Double(d) if d.is_finite() => Self::appendVCFDouble(output, *d),
                Value::Boolean(true) => {}
                Value::Integers(v) if v.len() == 1 => write!(output, "{}", v[0]).ok()?,
                Value::Doubles(v) if v.len() == 1 && v[0].is_finite() => {
                    Self::appendVCFDouble(output, v[0]);
                }
                _ => output.push_str(&Self::formatVCFField(value).ok()??),
            }
            if *flag || output.len() == end_key + 1 {
                output.truncate(end_key);
            }
        }
        if seen != attrs.len() {
            return None;
        }
        if output.len() == start {
            output.push_str(C::EMPTY_INFO_FIELD);
        }
        Some(())
    }

    fn planned_info<'a>(
        &'a self,
        attrs: &'a VariantAttributes,
        header: &VCFHeader,
    ) -> Option<Vec<InfoEntry<'a>>> {
        let plan = self.sorted_info(attrs, header)?;
        let mut entries = Vec::with_capacity(attrs.len());
        let mut seen = 0;
        for (key, flag) in plan.iter() {
            let Some(value) = attrs.get(key) else {
                continue;
            };
            seen += 1;
            let text = match value {
                Value::String(text) => Cow::Borrowed(text.as_str()),
                Value::Boolean(true) => Cow::Borrowed(""),
                Value::Boolean(false) => continue,
                Value::Null | Value::Missing => Cow::Borrowed(C::MISSING_VALUE_v4),
                // A failed conversion must be diagnosed in the original
                // bucket order, including any earlier missing-header error.
                _ => match Self::formatVCFField(value).ok()? {
                    Some(text) => Cow::Owned(text),
                    None => continue,
                },
            };
            entries.push((key.as_str(), *flag, text));
        }
        (seen == attrs.len()).then_some(entries)
    }

    fn write_info<W: fmt::Write + ?Sized>(
        &self,
        vc: &VariantContext,
        header: &VCFHeader,
        output: &mut W,
    ) -> Result<(), Error> {
        let attrs = vc.getAttributes();
        if attrs.is_empty() {
            return Ok(output.write_str(C::EMPTY_INFO_FIELD)?);
        }
        if attrs.len() > 1 {
            if let Some(entries) = self.planned_info(attrs, header) {
                return Self::emit_info(output, entries);
            }
        }
        let mut entries = Vec::with_capacity(attrs.len());
        // The builder tracks the map's actual iteration order, including
        // copy-constructor capacity and collisions. Validation follows this
        // order before the TreeMap sort used for output. An attribute view
        // can be replaced, in which case all current fields still need checks.
        let mut fields = Vec::with_capacity(attrs.len());
        let keys = vc.attributeKeysInIterationOrder();
        if !self.allowMissingFieldsInHeader && keys.len() == attrs.len() {
            fields.extend(keys.iter().filter_map(|k| attrs.get_key_value(k)));
        }
        if fields.len() != attrs.len() {
            fields.clear();
            fields.extend(attrs.iter());
        }
        for (key, value) in fields {
            let line = header.getInfoHeaderLine(key);
            if line.is_none() {
                self.check_missing(vc, key, "INFO")?;
            }
            let text = match value {
                Value::String(text) => Cow::Borrowed(text.as_str()),
                Value::Null | Value::Missing => Cow::Borrowed(C::MISSING_VALUE_v4),
                _ => match Self::formatVCFField(value)? {
                    Some(text) => Cow::Owned(text),
                    None => continue,
                },
            };
            let flag = line.is_some_and(|h| h.isFixedCount() && h.getCount().ok() == Some(0));
            entries.push((key.as_str(), flag, text));
        }
        entries.sort_by(|a, b| a.0.javaCompareTo(b.0).cmp(&0));
        Self::emit_info(output, entries)
    }

    fn emit_info<W: fmt::Write + ?Sized>(
        output: &mut W,
        entries: Vec<InfoEntry<'_>>,
    ) -> Result<(), Error> {
        if entries.is_empty() {
            output.write_str(C::EMPTY_INFO_FIELD)?;
        }
        for (i, (key, flag, value)) in entries.into_iter().enumerate() {
            if i > 0 {
                output.write_char(';')?;
            }
            output.write_str(key)?;
            if !value.is_empty() && !flag {
                output.write_char('=')?;
                output.write_str(&value)?;
            }
        }
        Ok(())
    }

    /// Empty strings represent present flags. None suppresses an absent flag.
    pub fn formatVCFField(value: &Value) -> Result<Option<String>, Error> {
        Ok(Some(match value {
            Value::Null | Value::Missing => C::MISSING_VALUE_v4.to_owned(),
            Value::Double(n) => Self::formatVCFDouble(*n),
            Value::Boolean(true) => String::new(),
            Value::Boolean(false) => return Ok(None),
            Value::List(values) => {
                let Some((first, rest)) = values.split_first() else {
                    return Self::formatVCFField(&Value::Null);
                };
                // Plain INFO strings are emitted verbatim. Reserve the final
                // size once instead of allocating a String per list element.
                if let Value::String(head) = first {
                    let size = rest.iter().try_fold(head.len(), |len, item| match item {
                        Value::String(text) => len.checked_add(1)?.checked_add(text.len()),
                        _ => None,
                    });
                    if let Some(size) = size {
                        let mut output = String::with_capacity(size);
                        output.push_str(head);
                        for item in rest {
                            if let Value::String(text) = item {
                                output.push(',');
                                output.push_str(text);
                            }
                        }
                        return Ok(Some(output));
                    }
                }
                let mut output = Self::formatVCFField(first)?.ok_or_else(|| {
                    Error::null("Cannot invoke \"String.length()\" because \"str\" is null")
                })?;
                for item in rest {
                    output.push(',');
                    output.push_str(Self::formatVCFField(item)?.as_deref().unwrap_or("null"));
                }
                output
            }
            Value::Integers(v) if !v.is_empty() => ParsingUtils::join(",", v),
            Value::Doubles(v) if !v.is_empty() => {
                ParsingUtils::join(",", v.iter().copied().map(Self::formatVCFDouble))
            }
            Value::Alleles(v) if !v.is_empty() => ParsingUtils::join(",", v),
            Value::Integers(_) | Value::Doubles(_) | Value::Alleles(_) => {
                C::MISSING_VALUE_v4.to_owned()
            }
            _ => value.to_string(),
        }))
    }

    /// VCFEncoder compares the signed value with 0.01. Negative values
    /// outside the near-zero cutoff therefore also use scientific notation.
    pub fn formatVCFDouble(d: f64) -> String {
        if !d.is_finite() {
            return Value::Double(d).to_string();
        }
        let mut out = String::new();
        Self::appendVCFDouble(&mut out, d);
        out
    }

    pub(crate) fn appendVCFDouble(dst: &mut String, d: f64) {
        if direct_vcf_decimal(d, dst).is_none() {
            dst.push_str(&Self::fallback_decimal(d));
        }
    }

    fn fallback_decimal(d: f64) -> String {
        if d < 0.01 {
            if d.abs() < 1e-20 {
                return "0.00".into();
            }
            let sign = if d.is_sign_negative() { "-" } else { "" };
            let text = format!("{:e}", d.abs());
            let (coefficient, exponent) = text.split_once('e').expect("finite scientific number");
            let mut exponent: i32 = exponent.parse().expect("decimal exponent");
            let mut digits = VariantContext::format_decimal_digits(coefficient, 3);
            if digits == "10.000" {
                digits = "1.000".into();
                exponent += 1;
            }
            return format!("{sign}{digits}e{exponent:+03}");
        }
        VariantContext::format_decimal(d, if d < 1.0 { 3 } else { 2 })
    }
    pub fn countOccurrences(c: char, s: &str) -> i32 {
        if c.len_utf16() != 1 {
            return 0;
        }
        s.encode_utf16().filter(|unit| *unit == c as u16).count() as i32
    }
    pub fn isMissingValue(s: &str) -> bool {
        s.bytes().all(|c| matches!(c, b'.' | b','))
    }

    /// The caller must not edit any allele array while its allele is a map key.
    #[expect(
        clippy::mutable_key_type,
        reason = "Retain the public Java allele map. Do not edit allele arrays while they are map keys."
    )]
    pub fn addGenotypeData(
        &self,
        vc: &VariantContext,
        alleleMap: &HashMap<Allele, String>,
        genotypeFormatKeys: &[String],
        builder: &mut String,
    ) -> Result<(), Error> {
        self.append_genotype_data(vc, alleleMap, genotypeFormatKeys, builder, false)
    }

    #[expect(
        clippy::mutable_key_type,
        reason = "Encoding only borrows the public allele map for lookups and never edits its keys."
    )]
    fn append_genotype_data<W: fmt::Write + ?Sized>(
        &self,
        vc: &VariantContext,
        allele_map: &HashMap<Allele, String>,
        keys: &[String],
        output: &mut W,
        buffered: bool,
    ) -> Result<(), Error> {
        let ploidy = vc.getMaxPloidy(2)?;
        let has_gt = keys.iter().any(|key| key == C::GENOTYPE_KEY);
        let mut fields = String::new();
        for sample in self.header()?.getGenotypeSamples() {
            output.write_char('\t')?;
            let missing;
            let g: &Genotype = match vc.getGenotype(sample.as_str())? {
                Some(g) => g,
                None => {
                    missing = GenotypeBuilder::createMissing(sample, ploidy)?;
                    &missing
                }
            };
            if buffered {
                // Only VCFWriter owns the destination here. A caller-provided
                // Appendable still observes exactly the original write calls.
                fields.clear();
                let mut keep = 0;
                let mut separated = has_gt;
                for key in keys {
                    if key == C::GENOTYPE_KEY {
                        if !g.isAvailable() {
                            return Err(Error::state("GTs cannot be missing for some samples if they are available for others in the record"));
                        }
                        Self::writeGtField(allele_map, output, g)?;
                        continue;
                    }
                    let start = fields.len();
                    if separated {
                        fields.push_str(C::GENOTYPE_FIELD_SEPARATOR);
                    }
                    let value_start = fields.len();
                    if !Self::append_format_value(&mut fields, g, key)? {
                        fields.truncate(start);
                        continue;
                    }
                    separated = true;
                    if self.outputTrailingFormatFields
                        || !Self::isMissingValue(&fields[value_start..])
                    {
                        keep = fields.len();
                    }
                }
                output.write_str(&fields[..keep])?;
                continue;
            }
            let mut attrs = Vec::with_capacity(keys.len());
            for key in keys {
                if key == C::GENOTYPE_KEY {
                    if !g.isAvailable() {
                        return Err(Error::state("GTs cannot be missing for some samples if they are available for others in the record"));
                    }
                    Self::writeGtField(allele_map, output, g)?;
                } else if let Some(value) = Self::genotype_field(g, key)? {
                    attrs.push(value);
                }
            }
            if !self.outputTrailingFormatFields {
                while attrs.last().is_some_and(|s| Self::isMissingValue(s)) {
                    attrs.pop();
                }
            }
            for (i, value) in attrs.iter().enumerate() {
                if i > 0 || has_gt {
                    output.write_str(C::GENOTYPE_FIELD_SEPARATOR)?;
                }
                output.write_str(value)?;
            }
        }
        Ok(())
    }

    /// Write one FORMAT field into the per-record scratch string. False
    /// means the entire field was suppressed, as for a false flag.
    fn append_format_value(out: &mut String, g: &Genotype, key: &str) -> Result<bool, Error> {
        use std::fmt::Write;
        match key {
            C::GENOTYPE_FILTER_KEY => out.push_str(g.getFilters().unwrap_or(C::PASSES_FILTERS_v4)),
            C::DEPTH_KEY | C::GENOTYPE_QUALITY_KEY => {
                let number = if key == C::DEPTH_KEY {
                    g.getDP()
                } else {
                    g.getGQ().min(C::MAX_GENOTYPE_QUAL)
                };
                if number == -1 {
                    out.push_str(C::MISSING_VALUE_v4);
                } else {
                    write!(out, "{number}")?;
                }
            }
            C::GENOTYPE_ALLELE_DEPTHS | C::GENOTYPE_PL_KEY => {
                let values = if key == C::GENOTYPE_ALLELE_DEPTHS {
                    g.getAD()
                } else {
                    g.getPL()
                };
                match values {
                    None => out.push_str(C::MISSING_VALUE_v4),
                    Some([]) => {
                        return Err(Error::new(
                            "java.lang.ArrayIndexOutOfBoundsException",
                            "Index 0 out of bounds for length 0",
                        ))
                    }
                    Some([first, rest @ ..]) => {
                        write!(out, "{first}")?;
                        for value in rest {
                            write!(out, ",{value}")?;
                        }
                    }
                }
            }
            _ => {
                return g.withExtendedAttribute(key, |value| {
                    match value {
                        None | Some(Value::Null | Value::Missing) => {
                            out.push_str(C::MISSING_VALUE_v4)
                        }
                        Some(Value::String(s)) => out.push_str(s),
                        Some(value) => match Self::formatVCFField(value)? {
                            None => return Ok(false),
                            Some(text) => out.push_str(&text),
                        },
                    }
                    Ok(true)
                })
            }
        }
        Ok(true)
    }

    fn genotype_field(g: &Genotype, field: &str) -> Result<Option<String>, Error> {
        if field == C::GENOTYPE_FILTER_KEY {
            return Ok(Some(g.getFilters().unwrap_or(C::PASSES_FILTERS_v4).into()));
        }
        if let Some(accessor) = IntGenotypeFieldAccessors::new().getAccessor(field) {
            return Ok(Some(match accessor.getValues(g).as_deref() {
                None => C::MISSING_VALUE_v4.to_owned(),
                Some([]) => {
                    return Err(Error::new(
                        "java.lang.ArrayIndexOutOfBoundsException",
                        "Index 0 out of bounds for length 0",
                    ))
                }
                Some([value]) => value.to_string(),
                Some(values) => ParsingUtils::join(",", values),
            }));
        }
        Self::formatVCFField(&g.getExtendedAttribute(field).unwrap_or(Value::Missing))
    }

    /// The caller must not edit any allele array while its allele is a map key.
    #[expect(
        clippy::mutable_key_type,
        reason = "Retain the public Java allele map. Do not edit allele arrays while they are map keys."
    )]
    pub fn writeGtField<W: fmt::Write + ?Sized>(
        alleleMap: &HashMap<Allele, String>,
        output: &mut W,
        g: &Genotype,
    ) -> Result<(), Error> {
        let mut write_allele = |allele: &Allele, separator: &str| -> Result<(), Error> {
            if !separator.is_empty() {
                output.write_str(separator)?;
            }
            let encoding = alleleMap.get(allele).ok_or_else(|| {
                Error::new(
                    "java.lang.RuntimeException",
                    format!("Allele {allele} is not an allele in the variant context"),
                )
            })?;
            output.write_str(encoding)?;
            Ok(())
        };
        write_allele(g.getAllele(0)?, "")?;
        let separator = if g.isPhased() { C::PHASED } else { C::UNPHASED };
        for allele in &g.getAlleles()[1..] {
            write_allele(allele, separator)?;
        }
        Ok(())
    }
    pub fn encodeGtField(vc: &VariantContext, g: &Genotype) -> Result<String, Error> {
        let mut builder = String::new();
        Self::writeGtField(&Self::buildAlleleStrings(vc), &mut builder, g)?;
        Ok(builder)
    }

    /// The caller must not edit any allele array while its allele is a map key.
    #[expect(
        clippy::mutable_key_type,
        reason = "Retain the public Java allele map. Do not edit allele arrays while they are map keys."
    )]
    pub fn buildAlleleStrings(vc: &VariantContext) -> HashMap<Allele, String> {
        let mut map = HashMap::with_capacity(vc.getAlleles().len() + 1);
        map.insert(Allele::NO_CALL, C::EMPTY_ALLELE.to_owned());
        for (i, allele) in vc.getAlleles().iter().enumerate() {
            map.insert(allele.clone(), i.to_string());
        }
        map
    }
}
