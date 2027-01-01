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
    /// Parse with the bounds errors of a Java ArrayList of expected tags.
    /// Existing slice-based entry points keep Arrays.asList semantics.
    pub(crate) fn parseLineWithArrayList(
        version: Version,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Fields, Error> {
        if matches!(version, Version::VCF3_2 | Version::VCF3_3) {
            VCF3Parser.parseLineWithArrayList(valueLine, expectedTagOrder, recommendedTags)
        } else {
            Self::parseLineWithRecommended(version, valueLine, expectedTagOrder, recommendedTags)
        }
    }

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
// Positions are delimited by ASCII bytes, so all slice boundaries are
// UTF-8 boundaries. Only a token split by quotes or escapes needs a join.
fn append_run<'a>(token: &mut std::borrow::Cow<'a, str>, run: &'a str) {
    if run.is_empty() {
        return;
    }
    if token.is_empty() {
        *token = std::borrow::Cow::Borrowed(run);
    } else {
        token.to_mut().push_str(run);
    }
}

impl VCFLineParser for VCF4Parser {
    fn parseLineWithRecommended(
        &self,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Fields, Error> {
        let mut fields = Fields::new();
        use std::borrow::Cow;
        let mut token = Cow::Borrowed("");
        let mut key = Cow::Borrowed("");
        let mut quoted = false;
        let mut start = 0;
        let mut bytes = valueLine.bytes().enumerate();
        while let Some((pos, c)) = bytes.next() {
            if quoted && c == b'\\' {
                // Inside quotes, keep an unknown escape verbatim. For a
                // literal quote or backslash, drop only the leading slash.
                if matches!(bytes.next(), Some((_, b'"' | b'\\'))) {
                    append_run(&mut token, &valueLine[start..pos]);
                    start = pos + 1;
                }
                continue;
            }
            if c != b'"' && (quoted || !matches!(c, b'<' | b'>' | b'=' | b',')) {
                continue;
            }
            append_run(&mut token, &valueLine[start..pos]);
            start = pos + 1;
            match c {
                b'"' => quoted = !quoted,
                b'<' if pos == 0 => {}
                b'<' | b'>' if start != valueLine.len() => {}
                b'=' => key = std::mem::replace(&mut token, Cow::Borrowed("")),
                _ => {
                    fields.insert(trim(&key), trim(&token));
                    token = Cow::Borrowed("");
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
impl VCF3Parser {
    /// Parse an expected-tag sequence supplied by an ArrayList in Java.
    /// The representation matters only when a field indexes past the end.
    fn parseLineWithArrayList(
        &self,
        valueLine: &str,
        expectedTagOrder: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Fields, Error> {
        self.parseLineWithRecommended(valueLine, expectedTagOrder, recommendedTags)
            .map_err(|error| match error {
                Error::ArrayIndexOutOfBounds(message) => {
                    crate::htsjdk::samtools::SAMException::indexOutOfBounds(message).into()
                }
                other => other,
            })
    }
}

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
