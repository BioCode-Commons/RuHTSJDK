//! Encode one VCF line at a time, without a line terminator.
//!
//! The Appendable overload accepts a Rust text sink. The returned strings
//! contain characters. File writers must apply VCF_CHARSET at the byte boundary.
#![allow(non_snake_case)]
use super::{VCFConstants as C, VCFHeader};
use crate::htsjdk::{
    samtools::util::{
        fast_hash::FastHashMap,
        java17_decimal::{formatFixed, formatScientific},
        JavaComparable,
    },
    tribble::util::ParsingUtils,
    variant::{
        bcf2::{transfer::text::Columns as CallColumns, BCF2LazyData},
        variantcontext::{
            writer::{Accessor, DPAccessor, GQAccessor, IntGenotypeFieldAccessors},
            Allele, Genotype, GenotypeBuilder, GenotypeError, Stored, VariantAttribute as Value,
            VariantContext, VariantContextError,
        },
    },
};
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt::{self, Write as _},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFEncoderError {
    class: &'static str,
    message: Option<String>,
}

use VCFEncoderError as Error;
impl Error {
    fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
        }
    }
    fn null(message: &str) -> Self {
        Self::new("java.lang.NullPointerException", message)
    }
    fn state(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalStateException", message)
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

impl From<VariantContextError> for Error {
    fn from(e: VariantContextError) -> Self {
        Self {
            class: e.className(),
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

#[derive(Clone)]
pub struct VCFEncoder {
    header: Option<Arc<VCFHeader>>,
    allowMissingFieldsInHeader: bool,
    outputTrailingFormatFields: bool,
    // Read from the header on first use.
    info: OnceLock<FastHashMap<String, InfoLine>>,
    calls: Arc<Mutex<Vec<CallsOf>>>,
}

/// The header of BCF records, and how their genotypes become text if that needs no decoder.
type CallsOf = (Arc<VCFHeader>, Option<Arc<CallColumns>>);

/// What the header says about an INFO field.
#[derive(Clone, Copy)]
struct InfoLine {
    /// Position of the name among those of all INFO lines in the order of a TreeMap.
    rank: u32,
    /// The line has Number=0, so the field appears without its value.
    bare: bool,
}

/// One entry of an INFO column.
struct InfoField<'a> {
    name: &'a str,
    text: Cow<'a, str>,
    line: Option<InfoLine>,
}

/// How a FORMAT column finds its text in a genotype.
enum GenotypeColumn<'a> {
    Alleles,
    Filters,
    Scalar(fn(&Genotype) -> i32),
    Integers(&'static dyn Accessor),
    Attribute(&'a str),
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
            allowMissingFieldsInHeader,
            outputTrailingFormatFields,
            info: OnceLock::new(),
            calls: Arc::default(),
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
        self.info = OnceLock::new();
        self.calls = Arc::default();
    }
    pub fn getVCFHeader(&self) -> Option<&VCFHeader> {
        self.header.as_deref()
    }
    pub(crate) fn shared_header(&self) -> Option<&Arc<VCFHeader>> {
        self.header.as_ref()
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
        let header = self.header()?;
        write!(
            output,
            "{}\t{}\t{}\t",
            context.getContig(),
            context.getStart(),
            context.getID(),
        )?;
        Self::write_bases(context.getReference(), output)?;
        output.write_char('\t')?;
        if context.isVariant() {
            for (i, alt) in context.getAlternateAlleles().iter().enumerate() {
                if i > 0 {
                    output.write_char(',')?;
                }
                Self::write_bases(alt, output)?;
            }
        } else {
            output.write_str(C::EMPTY_ALTERNATE_ALLELE_FIELD)?;
        }
        output.write_char('\t')?;
        if context.hasLog10PError() {
            let qual = context.getPhredScaledQual();
            if qual.trunc() == qual && qual.abs() < 1e9 {
                write!(output, "{}", qual as i64)?;
            } else {
                let qual = formatFixed(qual, 2);
                output.write_str(qual.strip_suffix(".00").unwrap_or(&qual))?;
            }
        } else {
            output.write_str(C::MISSING_VALUE_v4)?;
        }
        output.write_char('\t')?;
        self.write_filters(context, header, output)?;
        output.write_char('\t')?;
        self.write_info(context, header, output)?;

        let genotypes = context.getGenotypes();
        if genotypes.isLazyWithData() {
            if let Some(text) = genotypes.text_for_encoder() {
                output.write_char('\t')?;
                output.write_str(&text)?;
                return Ok(());
            }
            if let Some(text) = genotypes.getUnparsedGenotypeData::<&'static str>() {
                output.write_char('\t')?;
                output.write_str(*text)?;
                return Ok(());
            }
            if let Some(text) = self.binary_calls(context, header) {
                output.write_str(&text)?;
                return Ok(());
            }
        }
        let keys = context.genotype_keys(header)?;
        if !keys.is_empty() {
            for key in &keys {
                if !header.hasFormatLine(key) {
                    self.check_missing(context, key, "FORMAT")?;
                }
            }
            for (i, key) in keys.iter().enumerate() {
                let separator = if i == 0 {
                    "\t"
                } else {
                    C::GENOTYPE_FIELD_SEPARATOR
                };
                output.write_str(separator)?;
                output.write_str(key)?;
            }
            // As buildAlleleStrings, where a later allele takes the place of an equal one.
            let number = |allele: &Allele| {
                let index = context.getAlleles().iter().rposition(|a| a == allele);
                match index {
                    Some(i @ 0..=9) => Some(Cow::Borrowed(&"0123456789"[i..=i])),
                    Some(i) => Some(Cow::Owned(i.to_string())),
                    None => (*allele == Allele::NO_CALL).then_some(Cow::Borrowed(C::EMPTY_ALLELE)),
                }
            };
            self.append_genotype_data(context, number, &keys, output)?;
        }
        Ok(())
    }

    fn write_bases<W: fmt::Write + ?Sized>(allele: &Allele, output: &mut W) -> fmt::Result {
        match std::str::from_utf8(allele.getDisplayBases()) {
            Ok(bases) => output.write_str(bases),
            Err(_) => output.write_str(&allele.getDisplayString()),
        }
    }

    fn check_missing(&self, vc: &VariantContext, id: &str, field: &str) -> Result<(), Error> {
        if self.allowMissingFieldsInHeader {
            return Ok(());
        }
        Err(Error::state(format!("Key {id} found in VariantContext field {field} at {}:{} but this key isn't defined in the VCFHeader.  We require all VCFs to have complete VCF headers by default.", vc.getContig(), vc.getStart())))
    }

    fn write_filters<W: fmt::Write + ?Sized>(
        &self,
        vc: &VariantContext,
        header: &VCFHeader,
        output: &mut W,
    ) -> Result<(), Error> {
        if !vc.isFiltered() {
            output.write_str(if vc.filtersWereApplied() {
                C::PASSES_FILTERS_v4
            } else {
                C::UNFILTERED
            })?;
            return Ok(());
        }
        for filter in &vc.filter_order {
            if !header.hasFilterLine(filter) {
                self.check_missing(vc, filter, "FILTER")?;
            }
        }
        let mut filters: Vec<_> = vc.filter_order.iter().map(String::as_str).collect();
        filters.sort_by(|a, b| a.javaCompareTo(b).cmp(&0));
        for (i, filter) in filters.into_iter().enumerate() {
            if i > 0 {
                output.write_char(';')?;
            }
            output.write_str(filter)?;
        }
        Ok(())
    }

    // Equivalence: EQH-VCF-COLUMNS
    fn info_lines(&self, header: &VCFHeader) -> &FastHashMap<String, InfoLine> {
        self.info.get_or_init(|| {
            let mut names: Vec<_> = header
                .getInfoHeaderLines()
                .into_iter()
                .map(|line| line.getID())
                .collect();
            names.sort_by(|a, b| a.javaCompareTo(b).cmp(&0));
            names
                .into_iter()
                .zip(0..)
                .filter_map(|(name, rank)| {
                    let line = header.getInfoHeaderLine(name)?;
                    let bare = line.isFixedCount() && line.getCount().ok() == Some(0);
                    Some((name.to_owned(), InfoLine { rank, bare }))
                })
                .collect()
        })
    }

    // Equivalence: EQH-VCF-COLUMNS
    /// The fields in the order of the header. If one fails, `first_info_error` finds the one that
    /// HTSJDK reports.
    fn write_info<W: fmt::Write + ?Sized>(
        &self,
        vc: &VariantContext,
        header: &VCFHeader,
        output: &mut W,
    ) -> Result<(), Error> {
        let lines = self.info_lines(header);
        let stored = vc.getAttributes().stored();
        let entries = stored.iter();
        let mut fields = Vec::with_capacity(entries.len());
        for (name, value) in entries {
            let line = lines.get(name).copied();
            if line.is_none() && !self.allowMissingFieldsInHeader {
                self.first_info_error(vc, header)?;
            }
            let text = match value {
                Stored::Text(text) => Cow::Borrowed(text),
                Stored::Value(value) => match Self::format_field(value) {
                    Ok(Some(text)) => text,
                    Ok(None) => continue,
                    Err(error) => {
                        self.first_info_error(vc, header)?;
                        return Err(error);
                    }
                },
            };
            fields.push(InfoField { name, text, line });
        }
        if fields.is_empty() {
            output.write_str(C::EMPTY_INFO_FIELD)?;
        }
        fields.sort_unstable_by(|a, b| match (a.line, b.line) {
            (Some(x), Some(y)) => x.rank.cmp(&y.rank),
            _ => a.name.javaCompareTo(b.name).cmp(&0),
        });
        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                output.write_char(';')?;
            }
            output.write_str(field.name)?;
            if !field.text.is_empty() && !field.line.is_some_and(|line| line.bare) {
                output.write_char('=')?;
                output.write_str(&field.text)?;
            }
        }
        Ok(())
    }

    // Equivalence: EQH-VCF-COLUMNS
    /// The error of the first field that fails in the order of Java's getAttributes().
    fn first_info_error(&self, vc: &VariantContext, header: &VCFHeader) -> Result<(), Error> {
        let attrs = vc.getAttributes();
        for key in vc.info_order() {
            if !header.hasInfoLine(key) {
                self.check_missing(vc, key, "INFO")?;
            }
            Self::formatVCFField(&attrs[key])?;
        }
        Ok(())
    }

    /// `formatVCFField` without a copy of a text that is there already.
    fn format_field(value: &Value) -> Result<Option<Cow<'_, str>>, Error> {
        Ok(match value {
            Value::String(text) => Some(Cow::Borrowed(text)),
            Value::Boolean(true) => Some(Cow::Borrowed("")),
            Value::Null | Value::Missing => Some(Cow::Borrowed(C::MISSING_VALUE_v4)),
            _ => Self::formatVCFField(value)?.map(Cow::Owned),
        })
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
        if d < 0.01 {
            if d.abs() < 1e-20 {
                return "0.00".into();
            }
            return formatScientific(d, 3);
        }
        formatFixed(d, if d < 1.0 { 3 } else { 2 })
    }
    pub(crate) fn appendVCFDouble(dst: &mut String, d: f64) {
        dst.push_str(&Self::formatVCFDouble(d));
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
        let number = |allele: &Allele| alleleMap.get(allele).map(|s| Cow::Borrowed(s.as_str()));
        self.append_genotype_data(vc, number, genotypeFormatKeys, builder)
    }

    // Equivalence: EQH-BCF-CALLS
    /// The FORMAT and sample columns of a BCF record whose genotypes nobody has decoded.
    fn binary_calls(&self, context: &VariantContext, header: &VCFHeader) -> Option<String> {
        /// The headers that are remembered. A program that merges more files decodes the others.
        const HEADERS: usize = 16;
        let data = context
            .getGenotypes()
            .getUnparsedGenotypeData::<BCF2LazyData>()?;
        let alleles = context.getAlleles();
        if self.outputTrailingFormatFields || alleles.iter().any(Allele::isNoCall) {
            return None;
        }
        let mut known = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        let columns = match known
            .iter()
            .find(|(source, _)| Arc::ptr_eq(source, &data.header))
        {
            Some((_, columns)) => columns.clone()?,
            None if known.len() == HEADERS => return None,
            None => {
                let columns = CallColumns::new(&data.header, header).map(Arc::new);
                known.push((Arc::clone(&data.header), columns.clone()));
                columns?
            }
        };
        drop(known);
        let fields = usize::try_from(data.nGenotypeFields).ok()?;
        let mut text = String::with_capacity(2 * data.bytes.len());
        columns.append(&data.bytes, fields, alleles.len(), &mut text)?;
        Some(text)
    }

    // Equivalence: EQH-VCF-COLUMNS
    fn append_genotype_data<'a, W: fmt::Write + ?Sized>(
        &self,
        vc: &VariantContext,
        number: impl Fn(&Allele) -> Option<Cow<'a, str>>,
        keys: &[impl AsRef<str>],
        output: &mut W,
    ) -> Result<(), Error> {
        let ploidy = vc.getMaxPloidy(2)?;
        let accessors = IntGenotypeFieldAccessors::new();
        let columns: Vec<_> = keys
            .iter()
            .map(|key| match key.as_ref() {
                C::GENOTYPE_KEY => GenotypeColumn::Alleles,
                C::GENOTYPE_FILTER_KEY => GenotypeColumn::Filters,
                // Avoid allocating a singleton array for each sample's DP and GQ.
                C::DEPTH_KEY => GenotypeColumn::Scalar(|g| DPAccessor.getValue(g)),
                C::GENOTYPE_QUALITY_KEY => GenotypeColumn::Scalar(|g| GQAccessor.getValue(g)),
                field => accessors
                    .getAccessor(field)
                    .map_or(GenotypeColumn::Attribute(field), GenotypeColumn::Integers),
            })
            .collect();
        let has_gt = keys.iter().any(|key| key.as_ref() == C::GENOTYPE_KEY);
        let samples = self.header()?.getGenotypeSamples();
        let in_order = vc.genotypes_in_order_of(samples)?;
        let mut text = String::new();
        for (index, sample) in samples.iter().enumerate() {
            output.write_char('\t')?;
            let missing;
            let found = match in_order {
                Some(genotypes) => Some(&genotypes[index]),
                None => vc.getGenotype(sample.as_str())?,
            };
            let g: &Genotype = match found {
                Some(g) => g,
                None => {
                    missing = GenotypeBuilder::createMissing(sample, ploidy)?;
                    &missing
                }
            };
            // The fields after GT, and their length without missing values at the end.
            text.clear();
            let mut kept = 0;
            let mut separate = has_gt;
            for column in &columns {
                if matches!(column, GenotypeColumn::Alleles) {
                    if !g.isAvailable() {
                        return Err(Error::state("GTs cannot be missing for some samples if they are available for others in the record"));
                    }
                    Self::write_gt(&number, output, g)?;
                    continue;
                }
                let before = text.len();
                if separate {
                    text.push_str(C::GENOTYPE_FIELD_SEPARATOR);
                }
                let start = text.len();
                if !Self::write_genotype_field(g, column, &mut text)? {
                    text.truncate(before);
                    continue;
                }
                separate = true;
                if !Self::isMissingValue(&text[start..]) {
                    kept = text.len();
                }
            }
            if !self.outputTrailingFormatFields {
                text.truncate(kept);
            }
            output.write_str(&text)?;
        }
        Ok(())
    }

    // Most depths and capped qualities fit in one or two digits.
    fn write_integer(output: &mut String, value: i32) -> fmt::Result {
        if (0..100).contains(&value) {
            if value >= 10 {
                output.push(char::from(b'0' + (value / 10) as u8));
            }
            output.push(char::from(b'0' + (value % 10) as u8));
            Ok(())
        } else {
            write!(output, "{value}")
        }
    }

    /// Returns false for a field without any text, which has no separator either.
    fn write_genotype_field(
        g: &Genotype,
        column: &GenotypeColumn,
        output: &mut String,
    ) -> Result<bool, Error> {
        match column {
            GenotypeColumn::Alleles => return Ok(false),
            GenotypeColumn::Filters => {
                output.push_str(g.getFilters().unwrap_or(C::PASSES_FILTERS_v4));
            }
            GenotypeColumn::Scalar(get) => match get(g) {
                -1 => output.push_str(C::MISSING_VALUE_v4),
                value => Self::write_integer(output, value)?,
            },
            GenotypeColumn::Integers(accessor) => match accessor.getValues(g).as_deref() {
                None => output.push_str(C::MISSING_VALUE_v4),
                Some([]) => {
                    return Err(Error::new(
                        "java.lang.ArrayIndexOutOfBoundsException",
                        "Index 0 out of bounds for length 0",
                    ))
                }
                Some([first, rest @ ..]) => {
                    Self::write_integer(output, *first)?;
                    for value in rest {
                        output.push(',');
                        Self::write_integer(output, *value)?;
                    }
                }
            },
            GenotypeColumn::Attribute(field) => {
                return g.withExtendedAttributes(|attributes| {
                    let text = match attributes.get_stored(field) {
                        None => Some(Cow::Borrowed(C::MISSING_VALUE_v4)),
                        Some(Stored::Text(text)) => Some(Cow::Borrowed(text)),
                        Some(Stored::Value(value)) => Self::format_field(value)?,
                    };
                    output.push_str(text.as_deref().unwrap_or_default());
                    Ok(text.is_some())
                });
            }
        }
        Ok(true)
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
        let number = |allele: &Allele| alleleMap.get(allele).map(|s| Cow::Borrowed(s.as_str()));
        Self::write_gt(&number, output, g)
    }
    fn write_gt<'a, W: fmt::Write + ?Sized>(
        number: &impl Fn(&Allele) -> Option<Cow<'a, str>>,
        output: &mut W,
        g: &Genotype,
    ) -> Result<(), Error> {
        let mut write_allele = |allele: &Allele, separator: &str| -> Result<(), Error> {
            if !separator.is_empty() {
                output.write_str(separator)?;
            }
            let encoding = number(allele).ok_or_else(|| {
                Error::new(
                    "java.lang.RuntimeException",
                    format!("Allele {allele} is not an allele in the variant context"),
                )
            })?;
            output.write_str(&encoding)?;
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
