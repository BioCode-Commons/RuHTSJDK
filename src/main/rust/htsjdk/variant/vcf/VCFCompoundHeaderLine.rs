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

//! Fields common to INFO and FORMAT declarations, including site-dependent
//! cardinality and the VCF 3 and 4 encodings of an unbounded count.
#![allow(non_snake_case)]
use super::{
    VCFConstants as C, VCFHeaderLine, VCFHeaderLineCount as Count, VCFHeaderLineError as Error,
    VCFHeaderLineTranslator, VCFHeaderLineType as Type, VCFHeaderVersion as Version,
    VCFIDHeaderLine,
};
use crate::htsjdk::{
    samtools::util::{FormatUtil, JavaComparable, TupleElement},
    tribble::TribbleException,
    variant::variantcontext::{GenotypeLikelihoods, GenotypeLikelihoodsError, GenotypesContext},
};
use std::{
    any::Any,
    fmt,
    ops::Deref,
    sync::{Arc, OnceLock},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SupportedHeaderLineType {
    INFO,
    FORMAT,
}
impl SupportedHeaderLineType {
    pub const fn allowFlagValues(self) -> bool {
        matches!(self, Self::INFO)
    }
    pub const fn values() -> [Self; 2] {
        [Self::INFO, Self::FORMAT]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::INFO => "INFO",
            Self::FORMAT => "FORMAT",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().into_iter().find(|v|v.name() == name).ok_or_else(||
            format!("No enum constant htsjdk.variant.vcf.VCFCompoundHeaderLine.SupportedHeaderLineType.{name}"))
    }
}
impl fmt::Display for SupportedHeaderLineType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// The two Java constructor overloads are distinct even for INTEGER.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VCFFieldCount {
    Fixed(i32),
    Kind(Count),
}
impl From<i32> for VCFFieldCount {
    fn from(value: i32) -> Self {
        Self::Fixed(value)
    }
}
impl From<Count> for VCFFieldCount {
    fn from(value: Count) -> Self {
        Self::Kind(value)
    }
}

#[derive(Clone, Debug)]
pub struct VCFCompoundHeaderLine {
    base: VCFHeaderLine,
    name: String,
    count: i32,
    count_type: Count,
    // Standard declarations are shared in Java. Clones of a registry line
    // share the one-way Number promotion, including through repaired headers.
    shared_unbounded: Option<Arc<OnceLock<()>>>,
    description: String,
    ty: Type,
    line_type: SupportedHeaderLineType,
    source: Option<String>,
    version: Option<String>,
}
impl VCFCompoundHeaderLine {
    pub(super) fn initialize(
        line_type: SupportedHeaderLineType,
        name: Option<&str>,
        number: VCFFieldCount,
        ty: Option<Type>,
        description: Option<&str>,
        source: Option<&str>,
        version: Option<&str>,
    ) -> Result<Self, Error> {
        let (count_type, count) = match number {
            VCFFieldCount::Fixed(n) => (Count::INTEGER, n),
            VCFFieldCount::Kind(c) => (c, -1),
        };
        let details = || {
            format!(
                "key={line_type} name={} type={} desc={} lineType={line_type}",
                name.unwrap_or("null"),
                ty.map_or("null", Type::name),
                description.unwrap_or("null")
            )
        };
        if ty != Some(Type::Flag) && count_type == Count::INTEGER && count <= 0 {
            return Err(Error::IllegalArgument(format!(
                "Invalid count number, with fixed count the number should be 1 or higher: {} count={count}",details())));
        }
        let (Some(name), Some(ty), Some(description)) = (name, ty, description) else {
            return Err(Error::IllegalArgument(format!(
                "Invalid VCFCompoundHeaderLine: {}",
                details()
            )));
        };
        VCFHeaderLine::validate(name, "ID")?;
        Ok(Self {
            base: VCFHeaderLine::new(line_type.name(), "")?,
            name: name.into(),
            count: if ty == Type::Flag { 0 } else { count },
            count_type,
            shared_unbounded: None,
            ty,
            description: description.into(),
            line_type,
            source: source.map(str::to_owned),
            version: version.map(str::to_owned),
        })
    }
    pub(super) fn parse(
        line_type: SupportedHeaderLineType,
        line: &str,
        version: Version,
    ) -> Result<Self, Error> {
        let extended = version.isAtLeastAsRecentAs(Version::VCF4_2);
        let fields = VCFHeaderLineTranslator::parseLineWithArrayList(
            version,
            line,
            Some(&["ID", "Number", "Type", "Description"]),
            if extended {
                &["Source", "Version"]
            } else {
                &[]
            },
        )?;
        let name = fields.get("ID");
        let v4 = version.isAtLeastAsRecentAs(Version::VCF4_0);
        let number = match fields.get("Number").ok_or_else(|| {
            Error::NullPointer(
                "Cannot invoke \"String.equals(Object)\" because \"numberStr\" is null".into(),
            )
        })? {
            C::PER_ALTERNATE_COUNT => Count::A.into(),
            C::PER_ALLELE_COUNT => Count::R.into(),
            C::PER_GENOTYPE_COUNT => Count::G.into(),
            C::UNBOUNDED_ENCODING_v4 if v4 => Count::UNBOUNDED.into(),
            C::UNBOUNDED_ENCODING_v3 if !v4 => Count::UNBOUNDED.into(),
            s => {
                let n = FormatUtil::new().parseInt(s).map_err(Error::NumberFormat)?;
                if n < 0 {
                    return Err(TribbleException::invalidHeader(&format!(
                        "Count < 0 for fixed size VCF header field {}",
                        name.unwrap_or("null")
                    ))
                    .into());
                }
                VCFFieldCount::Fixed(n)
            }
        };
        let type_name = fields.get("Type").unwrap_or("null");
        let ty = Type::valueOf(type_name).map_err(|_|TribbleException::new(format!(
            "{type_name} is not a valid type in the VCF specification (note that types are case-sensitive)")))?;
        if ty == Type::Flag && !line_type.allowFlagValues() {
            return Err(Error::IllegalArgument(format!(
                "Flag is an unsupported type for this kind of field at line - {line}"
            )));
        }
        let description = fields
            .get("Description")
            .or(Some(VCFHeaderLine::UNBOUND_DESCRIPTION));
        let source = if extended { fields.get("Source") } else { None };
        let annotation_version = if extended {
            fields.get("Version")
        } else {
            None
        };
        Self::initialize(
            line_type,
            name,
            number,
            Some(ty),
            description,
            source,
            annotation_version,
        )
    }
    pub fn getID(&self) -> &str {
        &self.name
    }
    pub fn getDescription(&self) -> &str {
        &self.description
    }
    pub fn getType(&self) -> Type {
        self.ty
    }
    pub(super) fn share_standard_count(&mut self) {
        self.shared_unbounded = Some(Arc::new(OnceLock::new()));
    }
    fn count_fields(&self) -> (Count, i32) {
        if self
            .shared_unbounded
            .as_ref()
            .is_some_and(|shared| shared.get().is_some())
        {
            (Count::UNBOUNDED, -1)
        } else {
            (self.count_type, self.count)
        }
    }
    // A Java LinkedHashSet retains the insertion hash when an aliased
    // standard line is promoted to unbounded. Keep the insertion count in
    // the stored copy. Public access continues to read the shared value.
    pub(super) fn snapshot_standard_count(&mut self) {
        (self.count_type, self.count) = self.count_fields();
    }

    pub(super) fn standard_count_unchanged(&self) -> bool {
        (self.count_type, self.count) == self.count_fields()
    }

    pub fn getCountType(&self) -> Count {
        self.count_fields().0
    }
    pub fn isFixedCount(&self) -> bool {
        self.getCountType() == Count::INTEGER
    }
    pub fn getCount(&self) -> Result<i32, Error> {
        if self.isFixedCount() {
            Ok(self.count)
        } else {
            Err(
                TribbleException::new("Asking for header line count when type is not an integer")
                    .into(),
            )
        }
    }
    /// The count overload with a site's allele total and its maximum ploidy.
    /// Sites without genotype information default to diploid.
    pub fn getCountForSite(
        &self,
        nAlleles: i32,
        maxPloidy: i32,
    ) -> Result<i32, GenotypeLikelihoodsError> {
        match self.getCountType() {
            Count::INTEGER => Ok(self.count),
            Count::UNBOUNDED => Ok(-1),
            Count::A => Ok(nAlleles.wrapping_sub(1)),
            Count::R => Ok(nAlleles),
            Count::G => GenotypeLikelihoods::numLikelihoods(
                nAlleles,
                if maxPloidy == 0 { 2 } else { maxPloidy },
            ),
        }
    }
    /// Consult the actual genotype collection only for Number=G. This avoids
    /// decoding lazy sample data when cardinality is independent of ploidy.
    pub fn getCountForGenotypes(
        &self,
        nAlleles: i32,
        genotypes: &GenotypesContext,
    ) -> Result<i32, Box<dyn std::error::Error>> {
        if self.getCountType() == Count::G {
            return Ok(GenotypeLikelihoods::numLikelihoods(
                nAlleles,
                genotypes.getMaxPloidy(2)?,
            )?);
        }
        Ok(self.getCountForSite(nAlleles, 0)?)
    }
    pub fn getSource(&self) -> Option<&str> {
        self.source.as_deref()
    }
    pub fn getVersion(&self) -> Option<&str> {
        self.version.as_deref()
    }
    pub fn setSource<'a>(&mut self, source: impl Into<Option<&'a str>>) {
        self.source = source.into().map(str::to_owned);
    }
    pub fn setVersion<'a>(&mut self, version: impl Into<Option<&'a str>>) {
        self.version = version.into().map(str::to_owned);
    }
    pub fn setNumberToUnbounded(&mut self) {
        if let Some(shared) = &self.shared_unbounded {
            shared.get_or_init(|| ());
        } else {
            self.count_type = Count::UNBOUNDED;
            self.count = -1;
        }
    }
    pub fn allowFlagValues(&self) -> bool {
        self.line_type.allowFlagValues()
    }
    pub fn shouldBeAddedToDictionary(&self) -> bool {
        true
    }
    pub fn toStringEncoding(&self) -> String {
        let mut text = String::with_capacity(
            64 + self.name.len()
                + self.description.len()
                + self.source.as_ref().map_or(0, String::len)
                + self.version.as_ref().map_or(0, String::len),
        );
        text.push_str(self.line_type.name());
        text.push_str("=<");
        VCFHeaderLine::append_field(&mut text, "ID", &self.name);
        text.push_str(",Number=");
        match self.getCountType() {
            Count::A => text.push_str(C::PER_ALTERNATE_COUNT),
            Count::R => text.push_str(C::PER_ALLELE_COUNT),
            Count::G => text.push_str(C::PER_GENOTYPE_COUNT),
            Count::UNBOUNDED => text.push_str(C::UNBOUNDED_ENCODING_v4),
            Count::INTEGER => text.push_str(&self.count.to_string()),
        }
        text.push_str(",Type=");
        text.push_str(self.ty.name());
        text.push(',');
        VCFHeaderLine::append_field(&mut text, "Description", &self.description);
        if let Some(source) = &self.source {
            text.push(',');
            VCFHeaderLine::append_field(&mut text, "Source", source);
        }
        if let Some(version) = &self.version {
            text.push(',');
            VCFHeaderLine::append_field(&mut text, "Version", version);
        }
        text.push('>');
        text
    }
    pub fn toString(&self) -> String {
        self.toStringEncoding()
    }
    pub fn compareTo(&self, other: &(impl fmt::Display + ?Sized)) -> i32 {
        self.toString().javaCompareTo(&other.to_string())
    }
    pub fn equals(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<Self>() == Some(self)
    }
    pub fn sameLineTypeAndName(&self, other: &Self) -> bool {
        self.line_type == other.line_type && self.name == other.name
    }
    pub fn equalsExcludingDescription(&self, other: &Self) -> bool {
        self.count_fields() == other.count_fields()
            && self.ty == other.ty
            && self.sameLineTypeAndName(other)
    }
    /// JVM enum hashes depend on runtime object identities. The standalone
    /// Rust hash substitutes enum ordinals for those process-local inputs.
    pub fn hashCode(&self) -> i32 {
        self.hashCodeWithEnumHashes(
            self.getCountType().ordinal(),
            self.ty.ordinal(),
            self.line_type.ordinal(),
        )
    }
    /// Evaluate the Java hash formula for caller-supplied enum identities.
    /// HTSJDK includes Source and Version in the hash but ignores them in equality.
    pub(crate) fn hashCodeWithEnumHashes(
        &self,
        countHash: i32,
        typeHash: i32,
        lineHash: i32,
    ) -> i32 {
        [
            self.name.javaHashCode(),
            self.count_fields().1,
            countHash,
            self.description.javaHashCode(),
            typeHash,
            lineHash,
            self.source.javaHashCode(),
            self.version.javaHashCode(),
        ]
        .into_iter()
        .fold(self.base.hashCode(), |acc, v| {
            acc.wrapping_mul(31).wrapping_add(v)
        })
    }
}
impl PartialEq for VCFCompoundHeaderLine {
    fn eq(&self, other: &Self) -> bool {
        self.base == other.base
            && self.equalsExcludingDescription(other)
            && self.description == other.description
    }
}
impl Eq for VCFCompoundHeaderLine {}
impl Deref for VCFCompoundHeaderLine {
    type Target = VCFHeaderLine;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl VCFIDHeaderLine for VCFCompoundHeaderLine {
    fn getID(&self) -> &str {
        &self.name
    }
}
impl fmt::Display for VCFCompoundHeaderLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.toStringEncoding())
    }
}

macro_rules! compound_header {
    ($ty:ident) => {
        impl $ty {
            pub fn equals(&self, other: &dyn std::any::Any) -> bool {
                other.downcast_ref::<Self>() == Some(self)
            }
        }
        impl std::ops::Deref for $ty {
            type Target = super::VCFCompoundHeaderLine;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }
        impl std::ops::DerefMut for $ty {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.0
            }
        }
        impl super::VCFIDHeaderLine for $ty {
            fn getID(&self) -> &str {
                self.0.getID()
            }
        }
        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }
    };
}
pub(super) use compound_header;
