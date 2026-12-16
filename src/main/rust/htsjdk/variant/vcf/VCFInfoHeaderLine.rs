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

//! VCF INFO metadata. Both integer and symbolic counts support optional
//! annotation provenance.
#![allow(non_snake_case)]
use super::{
    vcf_compound_header_line::compound_header, SupportedHeaderLineType, VCFCompoundHeaderLine,
    VCFFieldCount, VCFHeaderLineError as Error, VCFHeaderLineType as Type, VCFHeaderVersion,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFInfoHeaderLine(VCFCompoundHeaderLine);
compound_header!(VCFInfoHeaderLine);
impl VCFInfoHeaderLine {
    pub fn new(
        name: &str,
        count: impl Into<VCFFieldCount>,
        ty: Type,
        description: &str,
    ) -> Result<Self, Error> {
        Self::withSource(name, count, ty, description, None, None)
    }
    pub fn withSource(
        name: &str,
        count: impl Into<VCFFieldCount>,
        ty: Type,
        description: &str,
        source: Option<&str>,
        version: Option<&str>,
    ) -> Result<Self, Error> {
        Self::fromOptional(
            Some(name),
            count,
            Some(ty),
            Some(description),
            source,
            version,
        )
    }
    pub fn fromOptional(
        name: Option<&str>,
        count: impl Into<VCFFieldCount>,
        ty: Option<Type>,
        description: Option<&str>,
        source: Option<&str>,
        version: Option<&str>,
    ) -> Result<Self, Error> {
        VCFCompoundHeaderLine::initialize(
            SupportedHeaderLineType::INFO,
            name,
            count.into(),
            ty,
            description,
            source,
            version,
        )
        .map(Self)
    }
    pub fn parse(line: &str, version: VCFHeaderVersion) -> Result<Self, Error> {
        VCFCompoundHeaderLine::parse(SupportedHeaderLineType::INFO, line, version).map(Self)
    }
}
