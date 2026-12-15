//! VCF 4.3 percent escapes encode individual character values.
#![allow(non_snake_case)]
use super::VCFTextTransformer;
use crate::htsjdk::samtools::util::StringUtil;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default)]
pub struct VCFPercentEncodedTextTransformer;
impl VCFPercentEncodedTextTransformer {
    pub const fn new() -> Self {
        Self
    }

    /// Decode each valid escape once. The original Java implementation reads
    /// two UTF-16 units using Integer.parseInt with radix 16. The resulting
    /// value fits in a single character, even when it exceeds ASCII.
    pub fn decodePercentEncodedChars(rawText: &str) -> Cow<'_, str> {
        let Some(start) = rawText.find('%') else {
            return Cow::Borrowed(rawText);
        };
        let mut result = String::with_capacity(rawText.len());
        result.push_str(&rawText[..start]);
        let mut input = rawText[start..].chars();
        while let Some(c) = input.next() {
            if c == '%' {
                let mut lookahead = input.clone();
                if let (Some(hi), Some(lo)) = (lookahead.next(), lookahead.next()) {
                    if let Some(value) = Self::parseEscape(hi, lo) {
                        result.push(char::from(value));
                        input = lookahead;
                        continue;
                    }
                }
            }
            result.push(c);
        }
        Cow::Owned(result)
    }

    fn parseEscape(hi: char, lo: char) -> Option<u8> {
        let low = StringUtil::fromHexDigit(lo).ok()?;
        match hi {
            '+' => Some(low),
            // Character.toChars rejects negative code points.
            '-' => (low == 0).then_some(0),
            _ => Some((StringUtil::fromHexDigit(hi).ok()? << 4) | low),
        }
    }
}
impl VCFTextTransformer for VCFPercentEncodedTextTransformer {
    fn decodeText<'a>(&self, rawPart: &'a str) -> Cow<'a, str> {
        Self::decodePercentEncodedChars(rawPart)
    }
}
