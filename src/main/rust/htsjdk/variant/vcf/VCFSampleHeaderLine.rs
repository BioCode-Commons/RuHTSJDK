//! Structured SAMPLE metadata with an ID and arbitrary additional tags.
#![allow(non_snake_case)]
use super::{
    vcf_simple_header_line::simple_header, VCFConstants, VCFHeaderLineError as Error,
    VCFHeaderVersion, VCFSimpleHeaderLine,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFSampleHeaderLine(VCFSimpleHeaderLine);
simple_header!(VCFSampleHeaderLine);
impl VCFSampleHeaderLine {
    pub fn new(line: &str, version: VCFHeaderVersion) -> Result<Self, Error> {
        VCFSimpleHeaderLine::parse(line, version, VCFConstants::SAMPLE_HEADER_KEY, None).map(Self)
    }
}
