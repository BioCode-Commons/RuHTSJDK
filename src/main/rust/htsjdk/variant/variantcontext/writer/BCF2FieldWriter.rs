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
    super::{Allele, Genotype, VariantAttribute as Value, VariantContext},
    Accessor, BCF2Encoder, BCF2FieldEncoder, BCF2FieldEncoderKind, DPAccessor, GQAccessor,
    IntGenotypeFieldAccessors,
};
use crate::htsjdk::variant::{
    bcf2::{BCF2Error as Error, BCF2Type as Type, BCF2Utils as Utils},
    vcf::{VCFConstants as C, VCFHeader},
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

#[derive(Default)]
struct GenotypeAlleles {
    reference: Option<Allele>,
    first_alt: Option<Allele>,
    later_alts: Vec<Allele>,
}

impl GenotypeAlleles {
    fn build(&mut self, vc: &VariantContext) {
        self.reference = Some(vc.getReference().clone());
        self.first_alt = vc.getAlleles().get(1).cloned();
        // GTWriter only refreshes its additional allele map on sites
        // with at least two alternates.
        if vc.getNAlleles() > 2 {
            self.later_alts.clear();
            self.later_alts.extend_from_slice(&vc.getAlleles()[2..]);
        }
    }

    fn offset(&self, allele: &Allele) -> Result<i32, Error> {
        // GTWriter uses == for these three objects. Only later
        // alternates use equality of allele values.
        if self
            .reference
            .as_ref()
            .is_some_and(|r| allele.same_instance(r))
        {
            return Ok(0);
        }
        if self
            .first_alt
            .as_ref()
            .is_some_and(|a| allele.same_instance(a))
        {
            return Ok(1);
        }
        if allele.same_instance(&Allele::NO_CALL) {
            return Ok(-1);
        }
        self.later_alts
            .iter()
            .rposition(|a| a == allele)
            .map(|i| i as i32 + 2)
            .ok_or_else(|| {
                Error::new(
                    "java.lang.IllegalStateException",
                    format!("BUG: Couldn't find allele offset for allele {allele}"),
                )
            })
    }
}

pub struct BCF2FieldWriter {
    header: Arc<VCFHeader>,
    field: BCF2FieldEncoder,
    kind: Kind,
    accessor: Option<&'static dyn Accessor>,
    width: i32,
    ty: Option<Type>,
    gt: Option<Box<GenotypeAlleles>>,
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
            gt: (kind == Kind::GTWriter).then(Box::default),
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
    pub(crate) fn getValuesPerGenotype(&self) -> i32 {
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
    // IGF writers only accept validated integer accessors. Keep scalar
    // values on the stack and borrow AD/PL during each independent pass.
    fn with_integers<T>(&self, g: &Genotype, visit: impl FnOnce(&[i32]) -> T) -> T {
        let value = match self.getField() {
            C::DEPTH_KEY => DPAccessor.getValue(g),
            C::GENOTYPE_QUALITY_KEY => GQAccessor.getValue(g),
            _ => {
                let accessor = self.accessor.expect("validated integer field");
                let data = accessor.getValues(g);
                return visit(data.as_deref().unwrap_or_default());
            }
        };
        if value == -1 {
            visit(&[])
        } else {
            visit(&[value])
        }
    }
    fn genotype_value(&self, g: &Genotype) -> Value {
        if self.kind == Kind::FTGenotypesWriter {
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
                self.gt.as_mut().expect("GT writer").build(vc);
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
                    let sample_type = self.with_integers(g, Utils::determineIntegerTypeArray)?;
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
    pub fn site(&self, encoder: &mut BCF2Encoder, vc: &VariantContext) -> Result<(), Error> {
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
        _vc: &VariantContext,
        g: &Genotype,
    ) -> Result<(), Error> {
        let ty = self.encoding_type()?;
        if self.kind == Kind::IGFGenotypesWriter {
            return self.with_integers(g, |values| {
                BCF2FieldEncoder::encode_int_slice(encoder, values, ty, self.width)
            });
        }
        if self.kind != Kind::GTWriter {
            return self
                .field
                .encodeValue(encoder, &self.genotype_value(g), ty, self.width);
        }
        let gt = self.gt.as_ref().expect("GT writer");
        for i in 0..self.width {
            if let Some(allele) = g.getAlleles().get(i as usize) {
                let offset = gt.offset(allele)?;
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
