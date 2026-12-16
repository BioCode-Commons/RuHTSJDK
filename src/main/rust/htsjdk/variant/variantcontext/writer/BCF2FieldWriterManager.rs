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

//! Bind INFO and FORMAT header declarations to their BCF2 field writers.
#![allow(non_snake_case)]

use super::{
    BCF2Encoder, BCF2FieldEncoder, BCF2FieldEncoderKind as EncoderKind, BCF2FieldWriter,
    BCF2FieldWriterKind as WriterKind, IntGenotypeFieldAccessors,
};
use crate::htsjdk::variant::{
    bcf2::BCF2Error as Error,
    vcf::{VCFCompoundHeaderLine, VCFConstants as C, VCFHeader, VCFHeaderLineType as Type},
};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub struct BCF2FieldWriterManager {
    site: HashMap<String, BCF2FieldWriter>,
    genotypes: HashMap<String, BCF2FieldWriter>,
}

impl BCF2FieldWriterManager {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn setup(
        &mut self,
        header: impl Into<Arc<VCFHeader>>,
        _encoder: &mut BCF2Encoder,
        dictionary: &HashMap<String, i32>,
    ) -> Result<(), Error> {
        let header = header.into();
        for line in header.getInfoHeaderLines() {
            let field = Self::create_encoder(line, dictionary, false)?;
            let writer =
                BCF2FieldWriter::new(header.clone(), field, WriterKind::GenericSiteWriter)?;
            Self::add(&mut self.site, writer)?;
        }
        for line in header.getFormatHeaderLines() {
            let field = Self::create_encoder(line, dictionary, true)?;
            let kind = match line.getID() {
                C::GENOTYPE_KEY => WriterKind::GTWriter,
                C::GENOTYPE_FILTER_KEY => WriterKind::FTGenotypesWriter,
                _ if field.kind() == EncoderKind::IntArray => WriterKind::IGFGenotypesWriter,
                _ if line.getType() == Type::Integer => WriterKind::IntegerTypeGenotypesWriter,
                _ => WriterKind::StaticallyTypeGenotypesWriter,
            };
            let writer = BCF2FieldWriter::new(header.clone(), field, kind)?;
            Self::add(&mut self.genotypes, writer)?;
        }
        Ok(())
    }
    fn add(
        map: &mut HashMap<String, BCF2FieldWriter>,
        writer: BCF2FieldWriter,
    ) -> Result<(), Error> {
        let key = writer.getField();
        if map.contains_key(key) {
            return Err(Error::new(
                "java.lang.IllegalStateException",
                format!(
                    "BUG: field {key} already seen in VCFHeader while building BCF2 field encoders"
                ),
            ));
        }
        map.insert(key.to_owned(), writer);
        Ok(())
    }
    fn create_encoder(
        line: &VCFCompoundHeaderLine,
        dictionary: &HashMap<String, i32>,
        genotype: bool,
    ) -> Result<BCF2FieldEncoder, Error> {
        let kind = if genotype
            && IntGenotypeFieldAccessors::new()
                .getAccessor(line.getID())
                .is_some()
        {
            EncoderKind::IntArray
        } else if genotype && line.getID() == C::GENOTYPE_KEY {
            EncoderKind::GenericInts
        } else {
            match line.getType() {
                Type::Character | Type::String => EncoderKind::StringOrCharacter,
                Type::Flag => EncoderKind::Flag,
                Type::Float => EncoderKind::Float,
                Type::Integer if line.isFixedCount() && line.getCount()? == 1 => {
                    EncoderKind::AtomicInt
                }
                Type::Integer => EncoderKind::GenericInts,
            }
        };
        BCF2FieldEncoder::new(line, dictionary, kind)
    }
    pub fn getSiteFieldWriter(&mut self, field: &str) -> Option<&mut BCF2FieldWriter> {
        self.site.get_mut(field)
    }
    pub fn getGenotypeFieldWriter(&mut self, field: &str) -> Option<&mut BCF2FieldWriter> {
        self.genotypes.get_mut(field)
    }
    pub fn getWriter<'a, T>(&self, key: &str, map: &'a HashMap<String, T>) -> Option<&'a T> {
        map.get(key)
    }
}
