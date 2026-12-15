//! Decoding of text embedded in VCF fields.
#![allow(non_snake_case)]

use std::borrow::Cow;

/// The single-value and list overloads of the Java transformer. A decoder
/// may borrow the input when no transformation is required.
pub trait VCFTextTransformer {
    fn decodeText<'a>(&self, rawPart: &'a str) -> Cow<'a, str>;
    fn decodeTextList<'a>(&self, rawParts: &'a [String]) -> Cow<'a, [String]> {
        Cow::Owned(
            rawParts
                .iter()
                .map(|part| self.decodeText(part).into_owned())
                .collect(),
        )
    }
}
