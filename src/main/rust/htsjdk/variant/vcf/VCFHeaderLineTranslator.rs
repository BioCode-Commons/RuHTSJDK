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

//! VCF 3 positional headers and VCF 4 structured tag parsing.
#![allow(non_snake_case)]
use super::{VCFHeaderFields as Fields, VCFHeaderLineError as Error, VCFHeaderVersion as Version};
use crate::htsjdk::tribble::TribbleException;

pub struct VCFHeaderLineTranslator;
impl VCFHeaderLineTranslator {
    pub fn parseLine(
        version: Version,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
    ) -> Result<Fields, Error> {
        Self::parseLineWithRecommended(version, valueLine, expectedTagOrder, &[])
    }
    pub fn parseLineWithRecommended(
        version: Version,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Fields, Error> {
        let parser:&dyn VCFLineParser=match version{
            Version::VCF3_2|Version::VCF3_3=>&VCF3Parser,
            Version::VCF4_0|Version::VCF4_1|Version::VCF4_2|Version::VCF4_3=>&VCF4Parser,
            // The translator's dispatch table in 5.0.0 has no 4.4 entry.
            Version::VCF4_4=>return Err(Error::NullPointer("Cannot invoke \"htsjdk.variant.vcf.VCFLineParser.parseLine(String, java.util.List, java.util.List)\" because the return value of \"java.util.Map.get(Object)\" is null".into()))
        };
        parser.parseLineWithRecommended(valueLine, expectedTagOrder, recommendedTags)
    }
}

pub trait VCFLineParser {
    fn parseLine(
        &self,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
    ) -> Result<Fields, Error> {
        self.parseLineWithRecommended(valueLine, expectedTagOrder, &[])
    }
    fn parseLineWithRecommended(
        &self,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Fields, Error>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct VCF4Parser;
fn invalid(message: String) -> Error {
    TribbleException::invalidHeader(&message).into()
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}
impl VCFLineParser for VCF4Parser {
    fn parseLineWithRecommended(
        &self,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Fields, Error> {
        let mut fields = Fields::new();
        let mut token = String::new();
        let mut key = String::new();
        let mut quoted = false;
        let mut escape = false;
        for (pos, c) in valueLine.char_indices() {
            if c == '"' {
                if escape {
                    token.push(c);
                    escape = false;
                } else {
                    quoted = !quoted;
                }
            } else if quoted {
                if escape {
                    if c != '\\' {
                        token.push('\\');
                    }
                    token.push(c);
                    escape = false;
                } else if c == '\\' {
                    escape = true;
                } else {
                    token.push(c);
                }
            } else {
                match c {
                    '<' if pos == 0 => {}
                    '<' | '>' => {
                        if pos + 1 == valueLine.len() {
                            fields.insert(&key, trim(&token));
                        }
                    }
                    '=' => {
                        key = trim(&token).to_owned();
                        token.clear();
                    }
                    ',' => {
                        fields.insert(&key, trim(&token));
                        token.clear();
                    }
                    _ => token.push(c),
                }
            }
        }
        if quoted {
            return Err(invalid(format!(
                "Unclosed quote in header line value {valueLine}"
            )));
        }
        if let Some(expected) = expectedTagOrder {
            if fields.is_empty() && !expected.is_empty() {
                return Err(invalid(format!("Header with no tags is not supported when there are expected tags in line {valueLine}")));
            }
            // A trailing sequence of optional fields is permitted. Upstream
            // does not require that every expected field was present.
            for (i, (actual, required)) in fields.keys().zip(expected).enumerate() {
                if actual == *required {
                    continue;
                }
                if let Some(target) = expected.iter().position(|&key| key == actual) {
                    return Err(invalid(format!(
                        "Tag {actual} in wrong order (was #{}, expected #{}) in line {valueLine}",
                        i + 1,
                        target + 1
                    )));
                }
                if recommendedTags.contains(&actual) {
                    return Err(invalid(format!("Recommended tag {actual} must be listed after all expected tags in line {valueLine}")));
                }
                return Err(invalid(format!(
                    "Unexpected tag {actual} in line {valueLine}"
                )));
            }
        }
        Ok(fields)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct VCF3Parser;
impl VCFLineParser for VCF3Parser {
    fn parseLineWithRecommended(
        &self,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Fields, Error> {
        if !recommendedTags.is_empty() {
            return Err(TribbleException::internalCodecException(
                "Recommended tags are not allowed in VCFv3.x",
            )
            .into());
        }
        let expected = expectedTagOrder.ok_or_else(|| {
            Error::NullPointer(
                "Cannot invoke \"java.util.List.get(int)\" because \"expectedTagOrder\" is null"
                    .into(),
            )
        })?;
        let mut fields = Fields::new();
        let mut token = String::new();
        let mut quoted = false;
        let mut tag = 0;
        for c in valueLine.chars().map(Some).chain(std::iter::once(None)) {
            match c {
                Some('"') => quoted = !quoted,
                Some(c) if quoted || c != ',' => token.push(c),
                _ => {
                    let key = expected.get(tag).ok_or_else(|| {
                        Error::ArrayIndexOutOfBounds(format!(
                            "Index {tag} out of bounds for length {}",
                            expected.len()
                        ))
                    })?;
                    fields.insert(*key, std::mem::take(&mut token));
                    tag += 1;
                }
            }
        }
        if tag != expected.len() {
            return Err(Error::IllegalArgument(format!(
                "Unexpected tag count {tag}, we expected {}",
                expected.len()
            )));
        }
        for (actual, required) in fields.keys().zip(expected) {
            if actual != *required {
                return Err(Error::IllegalArgument(format!(
                    "Unexpected tag {actual} in string {valueLine}"
                )));
            }
        }
        Ok(fields)
    }
}
