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
use super::{BCF2Codec, BCF2Decoder, BCF2Error as Error, BCF2GenotypeFieldDecoders, BCF2LazyData};
use crate::htsjdk::variant::{
    variantcontext::{Allele, GenotypeBuilder, GenotypesContextError, LazyData, LazyParser},
    vcf::VCFHeader,
};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct BCF2LazyGenotypesDecoder {
    header: Arc<VCFHeader>,
    dictionary: Arc<[String]>,
    alleles: Vec<Allele>,
    nSamples: i32,
    nFields: i32,
}
impl BCF2LazyGenotypesDecoder {
    pub(super) fn new(
        header: Arc<VCFHeader>,
        dictionary: Arc<[String]>,
        alleles: Vec<Allele>,
        nSamples: i32,
        nFields: i32,
    ) -> Self {
        Self {
            header,
            dictionary,
            alleles,
            nSamples,
            nFields,
        }
    }
    pub fn parse(&self, data: &BCF2LazyData) -> Result<LazyData, Error> {
        let mut decoder = BCF2Decoder::fromRecordBytes(data.bytes.clone());
        let fields = BCF2GenotypeFieldDecoders::new(&self.header);
        let mut builders: Vec<_> = self
            .header
            .getGenotypeSamples()
            .iter()
            .take(self.nSamples as usize)
            .map(GenotypeBuilder::withName)
            .collect();
        for _ in 0..self.nFields {
            let offset = BCF2Codec::decode_offset(&mut decoder)?;
            let field = BCF2Codec::lookup(&self.dictionary, offset)?;
            let descriptor = decoder.readTypeDescriptor()?;
            let size = decoder.decodeNumberOfElements(descriptor)?;
            fields.getDecoder(field).decode(&self.alleles,field,&mut decoder,descriptor,size,&mut builders).map_err(|e|{
                if e.className()=="java.lang.ClassCastException"{
                    Error::tribble(format!("BUG: expected encoding of field {field} inconsistent with the value observed in the decoded value"))
                }else{e}
            })?;
        }
        Ok(LazyData::new(
            builders.iter().map(|gb| Arc::new(gb.make())).collect(),
            self.header
                .getSampleNamesInOrder()
                .unwrap_or_default()
                .to_vec(),
            self.header
                .getSampleNameToOffset()
                .cloned()
                .unwrap_or_default(),
        ))
    }
}
impl LazyParser<BCF2LazyData> for BCF2LazyGenotypesDecoder {
    fn parse(&self, data: &BCF2LazyData) -> Result<LazyData, GenotypesContextError> {
        Self::parse(self, data).map_err(|e| GenotypesContextError::Decode {
            class: e.className().to_owned(),
            message: e.getMessage().map(str::to_owned),
        })
    }
}
