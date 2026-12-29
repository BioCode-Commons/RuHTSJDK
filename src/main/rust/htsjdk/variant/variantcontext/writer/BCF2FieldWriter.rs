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

//! BCF2 field emission. FORMAT values share a type and a width across samples.
#![allow(non_snake_case)]

use super::{
    super::{Genotype, Stored, VariantAttribute as Value, VariantContext},
    Accessor, BCF2Encoder, BCF2FieldEncoder, BCF2FieldEncoderKind, IntGenotypeFieldAccessors,
};
use crate::htsjdk::variant::{
    bcf2::{BCF2Error as Error, BCF2Type as Type, BCF2Utils as Utils},
    vcf::VCFHeader,
};
use std::{fmt, sync::Arc};

/// Concrete implementations of BCF2FieldWriter.SiteWriter and GenotypesWriter.
#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub enum BCF2FieldWriterKind {
    GenericSiteWriter,
    StaticallyTypeGenotypesWriter,
    IntegerTypeGenotypesWriter,
    IGFGenotypesWriter,
    FTGenotypesWriter,
    GTWriter,
}
use BCF2FieldWriterKind as Kind;

pub struct BCF2FieldWriter {
    header: Arc<VCFHeader>,
    field: BCF2FieldEncoder,
    kind: Kind,
    accessor: Option<&'static dyn Accessor>,
    width: i32,
    ty: Option<Type>,
}

impl fmt::Display for BCF2FieldWriter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "BCF2FieldWriter {:?} with encoder {}",
            self.kind, self.field
        )
    }
}

impl BCF2FieldWriter {
    pub fn new(
        header: impl Into<Arc<VCFHeader>>,
        field: BCF2FieldEncoder,
        kind: Kind,
    ) -> Result<Self, Error> {
        let width = if kind != Kind::GenericSiteWriter && field.hasConstantNumElements() {
            field.numElements()?
        } else {
            -1
        };
        let accessor = if kind == Kind::IGFGenotypesWriter {
            let accessor = IntGenotypeFieldAccessors::new().getAccessor(field.getField());
            if field.kind() != BCF2FieldEncoderKind::IntArray || accessor.is_none() {
                return Err(Error::argument(format!(
                    "BUG: IntGenotypesWriter requires IntArray encoder for field {}",
                    field.getField()
                )));
            }
            accessor
        } else {
            None
        };
        Ok(Self {
            header: header.into(),
            ty: field.getStaticType(),
            field,
            kind,
            accessor,
            width,
        })
    }
    pub fn getHeader(&self) -> &VCFHeader {
        &self.header
    }
    pub fn getFieldEncoder(&self) -> &BCF2FieldEncoder {
        &self.field
    }
    pub fn getField(&self) -> &str {
        self.field.getField()
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn getValuesPerGenotype(&self) -> i32 {
        self.width
    }
    fn encoding_type(&self) -> Result<Type, Error> {
        self.ty.ok_or_else(|| {
            Error::new(
                "java.lang.IllegalStateException",
                format!("No genotype encoding type for field {}", self.getField()),
            )
        })
    }
    fn genotype_value(&self, g: &Genotype) -> Value {
        if let Some(accessor) = self.accessor {
            accessor
                .getValues(g)
                .map_or(Value::Null, |values| Value::Integers(values.into_owned()))
        } else if self.kind == Kind::FTGenotypesWriter {
            g.getFilters().map_or(Value::Null, Value::from)
        } else {
            g.getExtendedAttribute(self.getField())
                .unwrap_or(Value::Null)
        }
    }
    fn width_for(&self, vc: &VariantContext, g: &Genotype) -> Result<i32, Error> {
        if let Some(accessor) = self.accessor {
            Ok(accessor.getSize(g))
        } else {
            self.field.numElementsFor(vc, &self.genotype_value(g))
        }
    }
    pub fn start(&mut self, encoder: &mut BCF2Encoder, vc: &VariantContext) -> Result<(), Error> {
        match self.kind {
            Kind::GenericSiteWriter => return self.field.writeFieldKey(encoder),
            Kind::GTWriter => {
                if vc.getNAlleles() > Utils::MAX_ALLELES_IN_GENOTYPES {
                    return Err(Error::new("java.lang.IllegalStateException", format!(
                        "Current BCF2 encoder cannot handle sites with > {} alleles, but you have {} at {}:{}",
                        Utils::MAX_ALLELES_IN_GENOTYPES, vc.getNAlleles(), vc.getContig(), vc.getStart()
                    )));
                }
                self.ty = Some(Type::INT8);
                self.width = vc.getMaxPloidy(2)?;
            }
            Kind::IntegerTypeGenotypesWriter => {
                let mut values = Vec::new();
                for g in vc.getGenotypes().getGenotypes()? {
                    for v in Utils::toList(&self.genotype_value(g)) {
                        if !matches!(v, Value::Null) {
                            values.push(BCF2FieldEncoder::integer(&v)?);
                        }
                    }
                }
                self.ty = Some(Utils::determineIntegerTypeList(&values)?);
            }
            Kind::IGFGenotypesWriter => {
                let mut ty = Type::INT8;
                for g in vc.getGenotypes().getGenotypes()? {
                    let sample_type = self.field.getType(&self.genotype_value(g))?;
                    ty = Utils::maxIntegerType(ty, sample_type)?;
                    if ty == Type::INT32 {
                        break;
                    }
                }
                self.ty = Some(ty);
            }
            _ => {}
        }
        self.field.writeFieldKey(encoder)?;
        if !self.field.hasConstantNumElements() {
            self.width = if self.field.hasContextDeterminedNumElements() {
                self.field.numElementsForContext(vc)?
            } else {
                let mut width = -1;
                for g in vc.getGenotypes().getGenotypes()? {
                    width = width.max(self.width_for(vc, g)?);
                }
                width
            };
        }
        encoder.encodeType(self.width, self.encoding_type()?)
    }
    // Equivalence: EQH-INFO-BCF
    pub fn site(&self, encoder: &mut BCF2Encoder, vc: &VariantContext) -> Result<(), Error> {
        if self.field.kind() == BCF2FieldEncoderKind::StringOrCharacter {
            let value = vc.getAttributes().get_stored(self.getField());
            if let Some(value) = value.filter(|v| !matches!(v, Stored::Value(Value::Null))) {
                return self.field.encode_site_text(encoder, value);
            }
        }
        let value = vc.getAttribute(self.getField()).unwrap_or(&Value::Null);
        let ty = self.field.getType(value)?;
        if matches!(value, Value::Null) {
            encoder.encodeType(0, ty)
        } else {
            let count = self.field.numElementsFor(vc, value)?;
            encoder.encodeType(count, ty)?;
            self.field.encodeValue(encoder, value, ty, count)
        }
    }
    pub fn addGenotype(
        &self,
        encoder: &mut BCF2Encoder,
        vc: &VariantContext,
        g: &Genotype,
    ) -> Result<(), Error> {
        let ty = self.encoding_type()?;
        if self.kind != Kind::GTWriter {
            return self
                .field
                .encodeValue(encoder, &self.genotype_value(g), ty, self.width);
        }
        // Alleles are Rust values, so look them up by equality. Java compares the first two
        // by identity: a copy fails, but for the shared objects of single bases and symbols.
        let copied = vc.getGenotypes().copied_alleles();
        for i in 0..self.width {
            if let Some(allele) = g.getAlleles().get(i as usize) {
                let offset = vc.getAlleleIndex(allele);
                let unknown = offset < 0 && !allele.isNoCall()
                    || copied && offset <= 1 && allele.length() > 1 && !allele.isSymbolic();
                if unknown {
                    return Err(Error::new(
                        "java.lang.IllegalStateException",
                        format!("BUG: Couldn't find allele offset for allele {allele}"),
                    ));
                }
                let encoded = ((offset + 1) << 1) | i32::from(g.isPhased() && i != 0);
                encoder.encodeRawBytes(encoded, ty)?;
            } else {
                encoder.encodeRawBytes(ty.getMissingBytes(), ty)?;
            }
        }
        Ok(())
    }
    pub fn done(&mut self, _encoder: &mut BCF2Encoder, _vc: &VariantContext) -> Result<(), Error> {
        Ok(())
    }
}
