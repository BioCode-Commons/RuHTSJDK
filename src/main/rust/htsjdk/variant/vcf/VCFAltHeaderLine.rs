//! ALT metadata always uses HTSJDK's VCF 4 tag parser.
#![allow(non_snake_case)]
use super::{
    vcf_simple_header_line::simple_header, VCF4Parser, VCFConstants, VCFHeaderLineError as Error,
    VCFHeaderVersion, VCFLineParser, VCFSimpleHeaderLine,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFAltHeaderLine(VCFSimpleHeaderLine);
simple_header!(VCFAltHeaderLine);
impl VCFAltHeaderLine {
    pub fn new(line: &str, _version: VCFHeaderVersion) -> Result<Self, Error> {
        let fields = VCF4Parser.parseLine(line, Some(&["ID", "Description"]))?;
        VCFSimpleHeaderLine::fromFields(VCFConstants::ALT_HEADER_KEY, fields).map(Self)
    }
}
