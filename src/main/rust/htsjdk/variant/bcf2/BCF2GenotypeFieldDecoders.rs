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

//! Dispatch BCF FORMAT values into GenotypeBuilder's primary fields or
//! extension map. Decoders consume one fixed-width value per sample.
#![allow(non_snake_case)]
use super::{BCF2Decoder, BCF2Error as Error, BCF2Utils};
use crate::htsjdk::variant::{
    variantcontext::{Allele, GenotypeBuilder, VariantAttribute as Value},
    vcf::{VCFConstants as C, VCFHeader},
};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default)]
pub struct BCF2GenotypeFieldDecoders;
impl BCF2GenotypeFieldDecoders {
    pub fn new(_header: &VCFHeader) -> Self {
        Self
    }
    pub fn getDecoder(&self, field: &str) -> BCF2FieldDecoder {
        match field {
            C::GENOTYPE_KEY => BCF2FieldDecoder::GT,
            C::GENOTYPE_FILTER_KEY => BCF2FieldDecoder::FT,
            C::DEPTH_KEY => BCF2FieldDecoder::DP,
            C::GENOTYPE_ALLELE_DEPTHS => BCF2FieldDecoder::AD,
            C::GENOTYPE_PL_KEY => BCF2FieldDecoder::PL,
            C::GENOTYPE_QUALITY_KEY => BCF2FieldDecoder::GQ,
            _ => BCF2FieldDecoder::Generic,
        }
    }
}

/// Native counterpart of BCF2GenotypeFieldDecoders.Decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BCF2FieldDecoder {
    GT,
    FT,
    DP,
    AD,
    PL,
    GQ,
    Generic,
}
impl BCF2FieldDecoder {
    pub fn decode(
        self,
        siteAlleles: &[Allele],
        field: &str,
        decoder: &mut BCF2Decoder,
        typeDescriptor: u8,
        numElements: i32,
        gbs: &mut [GenotypeBuilder],
    ) -> Result<(), Error> {
        if self == Self::GT {
            return Self::decode_gt(siteAlleles, decoder, typeDescriptor, numElements, gbs);
        }
        for gb in gbs {
            match self {
                Self::GT => unreachable!(),
                Self::DP => {
                    gb.DP(decoder.decodeIntWithDescriptor(typeDescriptor, -1)?);
                }
                Self::GQ => {
                    gb.GQ(decoder.decodeIntWithDescriptor(typeDescriptor, -1)?);
                }
                Self::AD => {
                    if let Some(values) =
                        decoder.decodeIntArrayWithDescriptor(typeDescriptor, numElements)?
                    {
                        gb.AD(values);
                    } else {
                        gb.noAD();
                    }
                }
                Self::PL => {
                    if let Some(values) =
                        decoder.decodeIntArrayWithDescriptor(typeDescriptor, numElements)?
                    {
                        gb.PL(values);
                    } else {
                        gb.noPL();
                    }
                }
                Self::FT => match decoder.decodeTypedValueWithSize(typeDescriptor, numElements)? {
                    Value::Null => {
                        gb.filter(None);
                    }
                    Value::String(value) => {
                        gb.filter(value.as_str());
                    }
                    _ => {
                        return Err(Error::new(
                            "java.lang.ClassCastException",
                            "Expected a string genotype filter",
                        ))
                    }
                },
                Self::Generic => {
                    let value =
                        match decoder.decodeTypedValueWithSize(typeDescriptor, numElements)? {
                            Value::Null => continue,
                            Value::List(mut values) if values.len() == 1 => values.remove(0),
                            value => value,
                        };
                    gb.attribute(field, value)
                        .map_err(|e| Error::new(e.className(), e.getMessage()))?;
                }
            }
        }
        Ok(())
    }
    fn allele(alleles: &[Allele], encoded: i32) -> Result<Allele, Error> {
        let offset = encoded >> 1;
        if offset == 0 {
            return Ok(Allele::NO_CALL);
        }
        let i = offset - 1;
        alleles.get(i as usize).cloned().ok_or_else(|| {
            Error::new(
                "java.lang.IndexOutOfBoundsException",
                format!("Index {i} out of bounds for length {}", alleles.len()),
            )
        })
    }
    fn decode_gt(
        alleles: &[Allele],
        decoder: &mut BCF2Decoder,
        descriptor: u8,
        ploidy: i32,
        builders: &mut [GenotypeBuilder],
    ) -> Result<(), Error> {
        // Lookup can fail even for an empty field, but the returned type
        // is dereferenced only when Java actually reads an allele.
        let ty = BCF2Utils::decodeType(descriptor)?;
        if ploidy < 0 {
            return Err(Error::new(
                "java.lang.NegativeArraySizeException",
                ploidy.to_string(),
            ));
        }
        if ploidy == 0 {
            for gb in builders {
                gb.allelesOptional(None);
            }
            return Ok(());
        }
        if builders.is_empty() {
            return Ok(());
        }
        let ty = ty.ok_or_else(|| Error::null(
            "Cannot invoke \"htsjdk.variant.bcf2.BCF2Type.read(java.io.InputStream)\" because \"type\" is null",
        ))?;
        if alleles.len() == 2 && ploidy == 2 {
            // Fast path uses the second allele's phase bit even when the
            // second slot represents padding for a haploid sample.
            let mut cache: [Option<Arc<[Allele]>>; 9] = Default::default();
            for gb in builders {
                let a1 = decoder.decodeInt(ty)?;
                let a2 = decoder.decodeInt(ty)?;
                if a1 == ty.getMissingBytes() {
                    gb.allelesOptional(None);
                } else if a2 == ty.getMissingBytes() {
                    gb.alleles(vec![Self::allele(alleles, a1)?]);
                } else {
                    let i = (a1 >> 1).wrapping_mul(3).wrapping_add(a2 >> 1);
                    let entry = cache.get_mut(i as usize).ok_or_else(|| {
                        Error::new(
                            "java.lang.ArrayIndexOutOfBoundsException",
                            format!("Index {i} out of bounds for length 9"),
                        )
                    })?;
                    if entry.is_none() {
                        *entry = Some(Arc::from([
                            Self::allele(alleles, a1)?,
                            Self::allele(alleles, a2)?,
                        ]));
                    }
                    gb.shared_alleles(entry.as_ref().expect("cached allele pair").clone());
                }
                gb.phased(a2 & 1 != 0);
            }
        } else {
            for gb in builders {
                if let Some(encoded) = decoder.decodeIntArray(ploidy, ty, None)? {
                    let gt = encoded
                        .iter()
                        .map(|&n| Self::allele(alleles, n))
                        .collect::<Result<Vec<_>, _>>()?;
                    let phase = encoded.get(1).unwrap_or(&encoded[0]) & 1;
                    gb.alleles(gt).phased(phase != 0);
                } else {
                    gb.allelesOptional(None);
                }
            }
        }
        Ok(())
    }
}
