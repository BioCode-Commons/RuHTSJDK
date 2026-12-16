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

//! FILTER header definitions and their dictionary membership.
#![allow(non_snake_case)]
use super::{
    vcf_simple_header_line::simple_header, VCFHeaderLineError as Error, VCFHeaderVersion,
    VCFSimpleHeaderLine,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFFilterHeaderLine(VCFSimpleHeaderLine);
simple_header!(VCFFilterHeaderLine);

impl VCFFilterHeaderLine {
    pub fn new(name: &str, description: &str) -> Result<Self, Error> {
        VCFSimpleHeaderLine::new("FILTER", name, description).map(Self)
    }
    pub fn withName(name: &str) -> Result<Self, Error> {
        Self::new(name, name)
    }
    pub fn parse(line: &str, version: VCFHeaderVersion) -> Result<Self, Error> {
        VCFSimpleHeaderLine::parse(line, version, "FILTER", Some(&["ID", "Description"])).map(Self)
    }
    pub fn shouldBeAddedToDictionary(&self) -> bool {
        true
    }
    pub fn getDescription(&self) -> Option<&str> {
        self.getGenericFieldValue(VCFSimpleHeaderLine::DESCRIPTION_ATTRIBUTE)
    }
}
