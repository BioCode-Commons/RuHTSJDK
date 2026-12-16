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

//! VCF FORMAT metadata for sample fields.
#![allow(non_snake_case)]
use super::{
    vcf_compound_header_line::compound_header, SupportedHeaderLineType, VCFCompoundHeaderLine,
    VCFFieldCount, VCFHeaderLineError as Error, VCFHeaderLineType as Type, VCFHeaderVersion,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFFormatHeaderLine(VCFCompoundHeaderLine);
compound_header!(VCFFormatHeaderLine);
impl VCFFormatHeaderLine {
    pub fn new(
        name: &str,
        count: impl Into<VCFFieldCount>,
        ty: Type,
        description: &str,
    ) -> Result<Self, Error> {
        Self::fromOptional(Some(name), count, Some(ty), Some(description))
    }
    pub fn fromOptional(
        name: Option<&str>,
        count: impl Into<VCFFieldCount>,
        ty: Option<Type>,
        description: Option<&str>,
    ) -> Result<Self, Error> {
        let count = count.into();
        let line = VCFCompoundHeaderLine::initialize(
            SupportedHeaderLineType::FORMAT,
            name,
            count,
            ty,
            description,
            None,
            None,
        )?;
        // Only the Java int overload performs this additional check. The
        // symbolic-count overload allows Flag, while the parser rejects it.
        if matches!(count, VCFFieldCount::Fixed(_)) && ty == Some(Type::Flag) {
            return Err(Error::IllegalArgument(
                "Flag is an unsupported type for format fields".into(),
            ));
        }
        Ok(Self(line))
    }
    pub fn parse(line: &str, version: VCFHeaderVersion) -> Result<Self, Error> {
        VCFCompoundHeaderLine::parse(SupportedHeaderLineType::FORMAT, line, version).map(Self)
    }
}
