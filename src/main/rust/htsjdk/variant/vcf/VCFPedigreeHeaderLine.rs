//! Structured PEDIGREE metadata with an ID and arbitrary additional tags.
#![allow(non_snake_case)]
use super::{
    vcf_simple_header_line::simple_header, VCFConstants, VCFHeaderLineError as Error,
    VCFHeaderVersion, VCFSimpleHeaderLine,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFPedigreeHeaderLine(VCFSimpleHeaderLine);
simple_header!(VCFPedigreeHeaderLine);
impl VCFPedigreeHeaderLine {
    pub fn new(line: &str, version: VCFHeaderVersion) -> Result<Self, Error> {
        VCFSimpleHeaderLine::parse(line, version, VCFConstants::PEDIGREE_HEADER_KEY, None).map(Self)
    }
}
