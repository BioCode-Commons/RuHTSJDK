/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Decode BED columns and exon blocks. Coordinates are converted from the
//! file's zero-based starts using the selected offset.
#![allow(non_snake_case)]

use super::{BEDFeature, FullBEDFeature};
use crate::htsjdk::samtools::util::java_trim;
use crate::htsjdk::{
    samtools::util::{FileExtensions, FormatUtil, IOUtilError},
    tribble::{
        annotation::Strand,
        index::tabix::TabixFormat,
        readers::{AsciiLineReaderIterator, LineIterator, LineIteratorImpl, SynchronousLineReader},
        util::ParsingUtils,
        AbstractFeatureCodec, AsciiFeatureCodec, FeatureCodec, TribbleException,
    },
};
use std::{
    fmt,
    io::{self, Read},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StartOffset {
    ZERO,
    ONE,
}
impl StartOffset {
    pub const fn value(self) -> i32 {
        self as i32
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn values() -> [Self; 2] {
        [Self::ZERO, Self::ONE]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::ZERO => "ZERO",
            Self::ONE => "ONE",
        }
    }
    pub fn valueOf(s: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|v| v.name() == s)
            .ok_or_else(|| format!("No enum constant htsjdk.tribble.bed.BEDCodec.StartOffset.{s}"))
    }
}
impl fmt::Display for StartOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug)]
pub struct BEDCodec {
    base: AbstractFeatureCodec<FullBEDFeature>,
    offset: StartOffset,
}

impl Default for BEDCodec {
    fn default() -> Self {
        Self::new()
    }
}

impl BEDCodec {
    #[deprecated(note = "Use FileExtensions::BED")]
    pub const BED_EXTENSION: &'static str = FileExtensions::BED;

    pub const fn new() -> Self {
        Self::withStartOffset(StartOffset::ONE)
    }

    pub const fn withStartOffset(offset: StartOffset) -> Self {
        Self {
            base: AbstractFeatureCodec::new("htsjdk.tribble.bed.BEDFeature"),
            offset,
        }
    }
    pub const fn getStartOffset(&self) -> i32 {
        self.offset.value()
    }

    fn header(line: &str) -> bool {
        line.starts_with('#') || line.starts_with("track") || line.starts_with("browser")
    }

    pub fn readHeaderLine(&self, _line: &str) -> bool {
        false
    }

    /// String overload. Use FeatureCodec::decodeLoc for a stream source.
    pub fn decodeLoc(&self, line: &str) -> io::Result<Option<FullBEDFeature>> {
        self.decode(line)
    }

    /// String overload. The Java regular expression separates individual tabs
    /// and runs of spaces, retaining empty and trailing fields.
    pub fn decode(&self, line: &str) -> io::Result<Option<FullBEDFeature>> {
        if java_trim(line).is_empty() {
            return Ok(None);
        }
        if Self::header(line) {
            self.readHeaderLine(line);
            return Ok(None);
        }
        let mut fields = [""; 12];
        let mut remaining = line;
        let mut count = 0;
        for field in &mut fields {
            count += 1;
            if let Some(i) = remaining.find(['\t', ' ']) {
                *field = &remaining[..i];
                remaining = if remaining.as_bytes()[i] == b' ' {
                    remaining[i..].trim_start_matches(' ')
                } else {
                    &remaining[i + 1..]
                };
            } else {
                *field = remaining;
                break;
            }
        }
        self.decodeTokens(&fields[..count])
    }

    /// String array overload. Invalid optional scores end parsing after the
    /// name. An invalid mandatory coordinate still fails the entire record.
    pub fn decodeTokens<S: AsRef<str>>(&self, tokens: &[S]) -> io::Result<Option<FullBEDFeature>> {
        if tokens.len() < 2 {
            return Ok(None);
        }
        let start = integer(tokens[1].as_ref())?.wrapping_add(self.getStartOffset());
        let end = if tokens.len() > 2 {
            integer(tokens[2].as_ref())?
        } else {
            start
        };
        let mut feature = FullBEDFeature::new(tokens[0].as_ref(), start, end);
        if let Some(name) = tokens.get(3) {
            let name = name.as_ref();
            if name.as_bytes().contains(&b'"') {
                feature.setName(name.replace('"', "").as_str());
            } else {
                feature.setName(name);
            }
        }
        if let Some(score) = tokens.get(4) {
            let token = score.as_ref();
            // FormatUtil treats metric missing-value markers as NaN. The
            // BED parser uses Float.parseFloat, which rejects those markers.
            if matches!(token, "?" | "-?") {
                return Ok(Some(feature));
            }
            let Ok(value) = FormatUtil::new().parseFloat(token) else {
                return Ok(Some(feature));
            };
            feature.setScore(value);
        }
        if let Some(strand) = tokens.get(5) {
            let first = strand
                .as_ref()
                .trim_start_matches(|c| c <= ' ')
                .chars()
                .next()
                .unwrap_or(' ');
            feature.setStrand(Strand::decodeChar(first));
        }
        if let Some(color) = tokens.get(8) {
            let color = ParsingUtils::parseColor(color.as_ref()).map_err(|text| {
                if text.starts_with("Index ") {
                    out_of_bounds(text)
                } else {
                    java_error("java.lang.IllegalArgumentException", text)
                }
            })?;
            feature.setColor(color);
        }
        if tokens.len() >= 12 {
            self.create_exons(start, tokens, &mut feature)?;
        }
        Ok(Some(feature))
    }

    fn create_exons<S: AsRef<str>>(
        &self,
        start: i32,
        tokens: &[S],
        feature: &mut FullBEDFeature,
    ) -> io::Result<()> {
        let cd_start = integer(tokens[6].as_ref())?.wrapping_add(self.getStartOffset());
        let cd_end = integer(tokens[7].as_ref())?;
        let n = integer(tokens[9].as_ref())?;
        if n < 0 {
            return Err(java_error(
                "java.lang.NegativeArraySizeException",
                n.to_string(),
            ));
        }
        let count = n as usize;
        let sizes = exon_fields(tokens[10].as_ref(), count)?;
        let offsets = exon_fields(tokens[11].as_ref(), count)?;
        let reverse = feature.getStrand() == Strand::NEGATIVE;
        for i in 0..count {
            let offset = offsets
                .get(i)
                .ok_or_else(|| number_format("Cannot parse null string"))?;
            let exon_start = start.wrapping_add(integer(offset)?);
            let size = sizes
                .get(i)
                .ok_or_else(|| number_format("Cannot parse null string"))?;
            let exon_end = exon_start.wrapping_add(integer(size)?).wrapping_sub(1);
            let number = if reverse { n - i as i32 } else { i as i32 + 1 };
            feature
                .addExonWithCoordinates(exon_start, exon_end, cd_start, cd_end, number)
                .map_err(invalid)?;
        }
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
/// An exception of Java's own classes, which the readers of features pass on or look at.
fn java_error(class: &'static str, message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, IOUtilError::new(class, message))
}
fn number_format(message: impl Into<String>) -> io::Error {
    java_error("java.lang.NumberFormatException", message)
}
fn out_of_bounds(message: String) -> io::Error {
    java_error("java.lang.ArrayIndexOutOfBoundsException", message)
}
fn integer(value: &str) -> io::Result<i32> {
    FormatUtil::new().parseInt(value).map_err(number_format)
}

fn exon_fields(input: &str, count: usize) -> io::Result<Vec<&str>> {
    // A corrupt count must not force an allocation larger than its input.
    let mut fields = vec![""; count.min(input.len() + 1)];
    let used = ParsingUtils::splitInto(input, &mut fields, ',').map_err(out_of_bounds)?;
    fields.truncate(used);
    Ok(fields)
}

impl FeatureCodec for BEDCodec {
    type Record = FullBEDFeature;
    type Header = ();
    type Source<R: Read> = LineIteratorImpl<SynchronousLineReader<R>>;
    type IndexableSource<R: Read> = AsciiLineReaderIterator<R>;

    fn getFeatureType(&self) -> &'static str {
        self.base.getFeatureType()
    }

    fn canDecode(&self, path: &str) -> bool {
        let cleaned = if path.starts_with("http://") || path.starts_with("https://") {
            path.split_once('?').map_or(path, |(base, _)| base)
        } else {
            path
        };
        let lower = cleaned.to_ascii_lowercase();
        let candidate = if FileExtensions::BLOCK_COMPRESSED
            .iter()
            .any(|suffix| lower.ends_with(*suffix))
        {
            path.rsplit_once('.').map_or(path, |(prefix, _)| prefix)
        } else {
            path
        };
        candidate
            .to_ascii_lowercase()
            .ends_with(FileExtensions::BED)
    }

    fn getTabixFormat(&self) -> Result<TabixFormat, TribbleException> {
        Ok(TabixFormat::BED)
    }
}

impl AsciiFeatureCodec for BEDCodec {
    fn decodeLine(&mut self, line: &str) -> io::Result<Option<FullBEDFeature>> {
        BEDCodec::decode(self, line)
    }

    fn readActualHeader(&mut self, source: &mut dyn LineIterator) -> io::Result<Option<()>> {
        while source.hasNext()? && source.peek()?.is_some_and(Self::header) {
            self.readHeaderLine(&source.nextLine()?);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::throwable::throwable;

    #[test]
    fn failures_have_the_classes_of_java() {
        let number = "java.lang.NumberFormatException";
        let bounds = "java.lang.ArrayIndexOutOfBoundsException";
        for (color, exons, class, text) in [
            ("0,0,0", "x\t9\t0", number, "For input string: \"x\""),
            ("0,0,0", "2\t9,\t0,5", number, "For input string: \"\""),
            ("0,0,0", "3\t9,9\t0,5", number, "Cannot parse null string"),
            (
                "0,0,0",
                "0\t9\t0",
                bounds,
                "Index 0 out of bounds for length 0",
            ),
            (
                "0,0,0",
                "-1\t9\t0",
                "java.lang.NegativeArraySizeException",
                "-1",
            ),
            ("1,2", "0\t\t", bounds, "Index 2 out of bounds for length 2"),
            (
                "256,0,0",
                "0\t\t",
                "java.lang.IllegalArgumentException",
                "Color parameter outside of expected range: Red",
            ),
        ] {
            let line = format!("c\t1\t90\tn\t5\t+\t2\t80\t{color}\t{exons}");
            let error = BEDCodec::new().decode(&line).unwrap_err();
            let error = throwable(&error).expect(&line);
            assert_eq!(error.className(), class, "{line}");
            assert_eq!(error.getMessage().as_deref(), Some(text), "{line}");
        }
    }
}
