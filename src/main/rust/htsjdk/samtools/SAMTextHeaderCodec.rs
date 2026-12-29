/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! SAM header text rendering and parsing. Reading stops before the first
//! non-header line. Instances keep configuration, never the previous header.
#![allow(non_snake_case)]

use super::{
    util::{BinaryCodec, FormatUtil, IOUtilError, LineReader, Log},
    AbstractSAMHeaderRecord, GroupOrder, SAMException, SAMFileHeader, SAMFormatException,
    SAMProgramRecord, SAMReadGroupRecord, SAMSequenceDictionary, SAMSequenceRecord,
    SAMValidationError, SAMValidationErrorType as Kind, SortOrder, TextTagCodec,
    ValidationStringency,
};
use std::{
    fmt,
    io::{self, Write},
};

#[derive(Debug)]
pub enum SAMHeaderError {
    Format(SAMFormatException),
    Sequence(SAMException),
    IllegalArgument(String),
    NumberFormat(String),
    Io(io::Error),
}
impl SAMHeaderError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Format(e) => e.getClassName(),
            Self::Sequence(e) => e.getClassName(),
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
            Self::Io(e) => BinaryCodec::read_exception_class(e)
                .unwrap_or("htsjdk.samtools.util.RuntimeIOException"),
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for SAMHeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(e) => write!(f, "{e}"),
            Self::Sequence(e) => write!(f, "{e}"),
            Self::IllegalArgument(s) | Self::NumberFormat(s) => f.write_str(s),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for SAMHeaderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Format(e) => Some(e),
            Self::Sequence(e) => Some(e),
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}
impl From<io::Error> for SAMHeaderError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Clone, Debug)]
pub struct SAMTextHeaderCodec {
    stringency: ValidationStringency,
    zone_minutes: Option<i32>,
}
impl Default for SAMTextHeaderCodec {
    fn default() -> Self {
        Self::new()
    }
}
impl SAMTextHeaderCodec {
    pub const COMMENT_PREFIX: &'static str = "@CO\t";
    pub fn new() -> Self {
        Self {
            stringency: ValidationStringency::SILENT,
            zone_minutes: None,
        }
    }
    /// Use a fixed local offset for normalizing ISO-8601 DT fields, not the default time zone.
    /// Legacy English date forms are accepted by the same codec as text tags.
    pub fn withTimezoneOffset(mut self, minutes_east: i32) -> Self {
        self.zone_minutes = Some(minutes_east);
        self
    }
    pub fn setValidationStringency(
        &mut self,
        policy: impl Into<Option<ValidationStringency>>,
    ) -> Result<(), &'static str> {
        self.stringency = policy
            .into()
            .ok_or("null validationStringency not allowed")?;
        Ok(())
    }
    pub fn decode(
        &self,
        reader: &mut impl LineReader,
        source: Option<&str>,
    ) -> Result<SAMFileHeader, SAMHeaderError> {
        self.decodeWithWarnings(reader, source, |s| crate::err_println!("{s}"))
    }
    /// `warn` gets the messages about ignored errors, which HTSJDK does not log.
    pub fn decodeWithWarnings(
        &self,
        reader: &mut impl LineReader,
        source: Option<&str>,
        warn: impl FnMut(&str),
    ) -> Result<SAMFileHeader, SAMHeaderError> {
        let mut header = SAMFileHeader::new();
        self.decodeInto(reader, source, warn, &mut header)?;
        Ok(header)
    }

    // The dictionary codec needs the @HD state even if a later record fails.
    pub(super) fn decodeInto(
        &self,
        reader: &mut impl LineReader,
        source: Option<&str>,
        mut warn: impl FnMut(&str),
        header: &mut SAMFileHeader,
    ) -> Result<(), SAMHeaderError> {
        let mut sequences = Vec::new();
        let mut groups = Vec::new();
        let mut errors = Vec::new();
        while reader.peek()? == i32::from(b'@') {
            let Some(line) = reader.readLine()? else {
                break;
            };
            let mut context = LineContext {
                line: &line,
                source,
                number: reader.getLineNumber(),
                policy: self.stringency,
                errors: &mut errors,
            };
            let mut parts = line.split_terminator('\t');
            let kind = parts.next().unwrap_or_default();
            match kind {
                "@CO" => {
                    header.addComment(&line);
                    continue;
                }
                "@HD" | "@SQ" | "@PG" | "@RG" => {}
                _ => {
                    context.report(
                        Kind::UNRECOGNIZED_HEADER_TYPE,
                        "Unrecognized header record type",
                    )?;
                    continue;
                }
            }
            // The Java tokenizer drops a final empty field. Its large-line
            // fallback uses regex split and drops all trailing empties.
            let mut fields = parts.collect::<Vec<_>>();
            if fields.len() >= 1023 {
                while fields.last() == Some(&"") {
                    fields.pop();
                }
            }
            let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(fields.len());
            for field in fields {
                let Some((key, mut value)) = field.split_once(':').filter(|(_, v)| !v.is_empty())
                else {
                    context.report(
                        Kind::POORLY_FORMATTED_HEADER_TAG,
                        &format!("Problem parsing {kind} key:value pair"),
                    )?;
                    continue;
                };
                if let Some((_, previous)) = pairs.iter().find(|(k, _)| *k == key) {
                    if *previous != value {
                        context.report(Kind::HEADER_TAG_MULTIPLY_DEFINED,&format!("Problem parsing {kind} key:value pair {key}:{value} clashes with {key}:{previous}"))?;
                    }
                    continue;
                }
                if key.encode_utf16().count() != 2 {
                    context.report(Kind::HEADER_TAG_INVALID_KEY,&format!("Problem parsing {kind} key:value pair {key}:<value> key is not two characters"))?;
                    continue;
                }
                if key == "SO" && SortOrder::valueOf(value).is_err() {
                    match self.stringency {
                        ValidationStringency::STRICT=>return Err(SAMHeaderError::Format(SAMFormatException::withMessage(
                            format!("Found non-conforming header SO tag: {value}, exiting because VALIDATION_STRINGENCY=STRICT")))),
                        ValidationStringency::LENIENT=>Log::getInstance("SAMTextHeaderCodec").warn([format!("Found non-conforming header SO tag: {value}. Treating as 'unknown'.")]),
                        ValidationStringency::SILENT=>{}
                    }
                    value = SortOrder::unknown.name();
                }
                pairs.push((key, value));
            }
            let get = |tag: &str| pairs.iter().find(|(k, _)| *k == tag).map(|(_, v)| *v);
            let mut require = |tag: &str| -> Result<Option<&str>, SAMHeaderError> {
                let value = get(tag);
                if value.is_none() {
                    context.report(
                        Kind::HEADER_RECORD_MISSING_REQUIRED_TAG,
                        &format!("{kind} line missing {tag} tag"),
                    )?;
                }
                Ok(value)
            };
            match kind {
                "@HD" => {
                    if require("VN")?.is_none() {
                        continue;
                    }
                    if let Some(go) = get("GO") {
                        if GroupOrder::valueOf(go).is_err() {
                            context.report(
                                Kind::HEADER_TAG_NON_CONFORMING_VALUE,
                                &format!("@HD line has non-conforming GO tag value: {go}."),
                            )?;
                        }
                    }
                    for (k, v) in pairs {
                        header
                            .setAttribute(k, Some(v))
                            .map_err(|e| SAMHeaderError::IllegalArgument(e.to_owned()))?;
                    }
                }
                "@SQ" => {
                    let Some(name) = require("SN")? else { continue };
                    let Some(length) = require("LN")? else {
                        continue;
                    };
                    let length = FormatUtil::new()
                        .parseInt(length)
                        .map_err(SAMHeaderError::NumberFormat)?;
                    let mut record = SAMSequenceRecord::new(
                        SAMSequenceRecord::truncateSequenceName(name),
                        length,
                    )
                    .map_err(SAMHeaderError::Sequence)?;
                    transfer(&mut record, &pairs, &["SN", "LN"]);
                    sequences.push(record);
                }
                "@PG" => {
                    let Some(id) = require("ID")? else { continue };
                    let mut record = SAMProgramRecord::new(id);
                    transfer(&mut record, &pairs, &["ID"]);
                    header
                        .addProgramRecord(record)
                        .map_err(SAMHeaderError::IllegalArgument)?;
                }
                "@RG" => {
                    let Some(id) = require("ID")? else { continue };
                    require("SM")?;
                    let mut record = SAMReadGroupRecord::new(id);
                    transfer(&mut record, &pairs, &["ID"]);
                    if let Err(e) = record.getPredictedMedianInsertSize() {
                        let value = get("PI").unwrap_or_default();
                        context.reportCaused(
                            Kind::INVALID_PREDICTED_MEDIAN_INSERT_SIZE,
                            &format!("PI is not numeric: {value}"),
                            IOUtilError::new("java.lang.NumberFormatException", e),
                        )?;
                    }
                    if let Some(value) = get("DT") {
                        match TextTagCodec::new().decodeDate(value) {
                            Ok(date) => record.setRunDate(Some(match self.zone_minutes {
                                Some(minutes) => date.withTimezoneOffset(minutes),
                                None => date,
                            })),
                            Err(e) => context.reportCaused(
                                Kind::INVALID_DATE_STRING,
                                &format!("DT tag value '{value}' is not parseable as a date"),
                                e,
                            )?,
                        }
                    }
                    groups.push(record);
                }
                _ => unreachable!("Only recognized header lines reach tag processing"),
            }
        }
        header.setSequenceDictionary(
            SAMSequenceDictionary::fromSequences(sequences)
                .map_err(SAMHeaderError::IllegalArgument)?,
        );
        header.setReadGroups(groups);
        for error in &mut errors {
            error.setRecordNumber(-1);
            if self.stringency == ValidationStringency::LENIENT {
                warn(&format!("Ignoring SAM validation error: {error}"));
            }
        }
        header.setValidationErrors(errors);
        Ok(())
    }

    pub fn encode(&self, writer: &mut impl Write, header: &SAMFileHeader) -> io::Result<()> {
        self.encodeWithVersion(writer, header, false)
    }
    pub fn encodeWithVersion(
        &self,
        writer: &mut impl Write,
        header: &SAMFileHeader,
        keep_existing: bool,
    ) -> io::Result<()> {
        self.forEachLine(header, keep_existing, |line| {
            writer.write_all(line.as_bytes())?;
            writer.write_all(b"\n")
        })?;
        writer.flush()
    }
    pub fn getPGLine(&self, r: &SAMProgramRecord) -> String {
        r.getSAMString()
    }
    pub fn getRGLine(&self, r: &SAMReadGroupRecord) -> String {
        r.getSAMString()
    }
    pub fn getSQLine(&self, r: &SAMSequenceRecord) -> String {
        r.getSAMString()
    }
    fn forEachLine<E>(
        &self,
        header: &SAMFileHeader,
        keep_existing: bool,
        mut visit: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        visit(&Self::headerLine(header, keep_existing))?;
        for r in header.getSequenceDictionary().getSequences() {
            visit(&self.getSQLine(r))?;
        }
        for r in header.getReadGroups() {
            visit(&self.getRGLine(r))?;
        }
        for r in header.getProgramRecords() {
            visit(&self.getPGLine(r))?;
        }
        for comment in header.getComments() {
            visit(comment)?;
        }
        Ok(())
    }
    pub(super) fn render(header: &SAMFileHeader, keep_existing: bool) -> String {
        let mut out = String::new();
        let result = Self::new().forEachLine(header, keep_existing, |line| {
            out.push_str(line);
            out.push('\n');
            Ok::<(), std::convert::Infallible>(())
        });
        result.unwrap_or_else(|never| match never {});
        out
    }
    pub(super) fn headerLine(header: &SAMFileHeader, keep_existing: bool) -> String {
        Self::headerLineFromAttributes(header.getAttributes(), keep_existing)
    }

    pub(super) fn headerLineFromAttributes(
        attributes: &[(String, String)],
        keep_existing: bool,
    ) -> String {
        let mut line = String::from("@HD");
        if !keep_existing {
            line.push_str("\tVN:");
            line.push_str(SAMFileHeader::CURRENT_VERSION);
        }
        for (k, v) in attributes {
            if !keep_existing && k == "VN" {
                continue;
            }
            line.push('\t');
            line.push_str(k);
            line.push(':');
            if !keep_existing && k == "SO" && SortOrder::valueOf(v).is_err() {
                line.push_str("unknown");
            } else {
                line.push_str(v);
            }
        }
        line
    }
}

fn transfer(record: &mut dyn AbstractSAMHeaderRecord, fields: &[(&str, &str)], skip: &[&str]) {
    for &(k, v) in fields {
        if !skip.contains(&k) {
            record.setAttribute(k, Some(v));
        }
    }
}

struct LineContext<'a> {
    line: &'a str,
    number: i32,
    source: Option<&'a str>,
    policy: ValidationStringency,
    errors: &'a mut Vec<SAMValidationError>,
}
impl LineContext<'_> {
    fn reportCaused(
        &mut self,
        kind: Kind,
        reason: &str,
        cause: impl std::error::Error + Send + Sync + 'static,
    ) -> Result<(), SAMHeaderError> {
        self.report(kind, reason).map_err(|e| match e {
            SAMHeaderError::Format(e) => SAMHeaderError::Format(
                SAMFormatException::withMessageAndCause(e.to_string(), cause),
            ),
            e => e,
        })
    }
    fn report(&mut self, kind: Kind, reason: &str) -> Result<(), SAMHeaderError> {
        let message = format!("Error parsing SAM header. {reason}. Line:\n{}", self.line);
        if self.policy == ValidationStringency::STRICT {
            let file = self.source.map(|s| format!("File {s}")).unwrap_or_default();
            return Err(SAMHeaderError::Format(SAMFormatException::withMessage(
                format!("{message}; {file}; Line number {}", self.number),
            )));
        }
        let mut error = SAMValidationError::withRecordNumber(
            kind,
            Some(&message),
            None,
            i64::from(self.number),
        );
        error.setSource(self.source);
        self.errors.push(error);
        Ok(())
    }
}
