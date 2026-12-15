//! VCF versions before 4.3 leave percent escapes intact.
#![allow(non_snake_case)]
use super::VCFTextTransformer;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default)]
pub struct VCFPassThruTextTransformer;
impl VCFPassThruTextTransformer {
    pub const fn new() -> Self {
        Self
    }
}
impl VCFTextTransformer for VCFPassThruTextTransformer {
    fn decodeText<'a>(&self, rawPart: &'a str) -> Cow<'a, str> {
        Cow::Borrowed(rawPart)
    }
    fn decodeTextList<'a>(&self, rawParts: &'a [String]) -> Cow<'a, [String]> {
        Cow::Borrowed(rawParts)
    }
}
