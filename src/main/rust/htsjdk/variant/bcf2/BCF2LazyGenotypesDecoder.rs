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

//! Deferred decoder for the sample block of one BCF record. Each parse
//! uses its own builders so records can be decoded in any order.
#![allow(non_snake_case)]
use super::bcf2_codec::{number, typed, Dictionary, SHORT};
use super::{BCF2Codec, BCF2Decoder, BCF2Error as Error, BCF2GenotypeFieldDecoders, BCF2LazyData};
use crate::htsjdk::variant::{
    variantcontext::{
        Allele, Genotype, GenotypeBuilder, GenotypesContextError, LazyData, LazyParser,
        SharedLookup,
    },
    vcf::VCFHeader,
};
use std::sync::Arc;

#[derive(Debug, Default)]
pub(super) struct Samples {
    names: Vec<Arc<str>>,
    lookup: SharedLookup,
}
impl Samples {
    pub(super) fn new(header: &VCFHeader) -> Self {
        Self {
            names: header
                .getGenotypeSamples()
                .iter()
                .map(|s| Arc::from(s.as_str()))
                .collect(),
            lookup: (
                Arc::new(header.getSampleNameToOffset().cloned().unwrap_or_default()),
                Arc::new(
                    header
                        .getSampleNamesInOrder()
                        .unwrap_or_default()
                        .iter()
                        .cloned()
                        .map(Some)
                        .collect(),
                ),
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BCF2LazyGenotypesDecoder {
    samples: Arc<Samples>,
    dictionary: Arc<Dictionary>,
    alleles: Arc<[Allele]>,
    nSamples: i32,
    nFields: i32,
}
impl BCF2LazyGenotypesDecoder {
    pub(super) fn new(
        samples: Arc<Samples>,
        dictionary: Arc<Dictionary>,
        alleles: Arc<[Allele]>,
        nSamples: i32,
        nFields: i32,
    ) -> Self {
        Self {
            samples,
            dictionary,
            alleles,
            nSamples,
            nFields,
        }
    }
    // Equivalence: EQH-BCF-READ
    /// Limit speculative expansion to few samples and short, complete arrays.
    pub(super) fn bounded(&self, data: &BCF2LazyData) -> bool {
        if self.nFields > 12 || data.bytes.len() > SHORT {
            return false;
        }
        let mut bytes = &data.bytes[..];
        for _ in 0..self.nFields {
            let Some(field) = number(&mut bytes).and_then(|i| self.dictionary.get(i)) else {
                return false;
            };
            let Some((_, n)) = typed(&mut bytes, self.nSamples as usize) else {
                return false;
            };
            if n > 16
                || n == 0
                || field.name.len() > 64
                || (matches!(&*field.name, "DP" | "GQ") && n != 1)
            {
                return false;
            }
        }
        true
    }

    fn calls(&self, data: &BCF2LazyData) -> Result<Vec<Arc<Genotype>>, Error> {
        let mut decoder = BCF2Decoder::fromRecordBytes(data.bytes.clone());
        let fields = BCF2GenotypeFieldDecoders::new(&data.header);
        let template = GenotypeBuilder::new();
        let mut builders: Vec<_> = self
            .samples
            .names
            .iter()
            .take(self.nSamples as usize)
            .map(|s| template.for_sample(s.clone()))
            .collect();
        for _ in 0..self.nFields {
            let offset = BCF2Codec::decode_offset(&mut decoder)?;
            let field = &BCF2Codec::lookup(&self.dictionary, offset)?.name;
            let descriptor = decoder.readTypeDescriptor()?;
            let size = decoder.decodeNumberOfElements(descriptor)?;
            fields.getDecoder(field).decode(&self.alleles,field,&mut decoder,descriptor,size,&mut builders).map_err(|e|{
                if e.className()=="java.lang.ClassCastException"{
                    Error::tribble(format!("BUG: expected encoding of field {field} inconsistent with the value observed in the decoded value"))
                }else{e}
            })?;
        }
        Ok(builders
            .into_iter()
            .map(|gb| Arc::new(gb.into_genotype()))
            .collect())
    }
    pub fn parse(&self, data: &BCF2LazyData) -> Result<LazyData, Error> {
        Ok(LazyData::new(
            self.calls(data)?,
            self.samples.lookup.1.iter().flatten().cloned().collect(),
            (*self.samples.lookup.0).clone(),
        ))
    }
    pub(super) fn shared(&self, data: &BCF2LazyData) -> Result<LazyData, GenotypesContextError> {
        self.calls(data)
            .map(|calls| LazyData::withSharedLookup(calls, self.samples.lookup.clone()))
            .map_err(|e| GenotypesContextError::Decode {
                class: e.className(),
                message: e.getMessage().map(str::to_owned),
            })
    }
}
impl LazyParser<BCF2LazyData> for BCF2LazyGenotypesDecoder {
    fn parse(&self, data: &BCF2LazyData) -> Result<LazyData, GenotypesContextError> {
        Self::parse(self, data).map_err(|e| GenotypesContextError::Decode {
            class: e.className(),
            message: e.getMessage().map(str::to_owned),
        })
    }
}
