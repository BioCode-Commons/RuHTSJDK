/*
 * The MIT License
 *
 * Copyright (c) 2012 The Broad Institute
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

//! Parse one SAM alignment with a shared immutable file header.
//!
//! The line and field slices are borrowed for one call. Returned records
//! own their fields. A typed factory closure provides the createSAMRecord
//! operation without requiring a BAM decoder or reader implementation.
#![allow(non_snake_case)]

use super::{
    util::FormatUtil, SAMAttributeError, SAMFileHeader, SAMFileSource, SAMFormatException,
    SAMRecord, SAMRecordError, SAMSequenceRecord, SamFlagField, SamFlagFieldError, TextTagCodec,
    ValidationStringency,
};
use std::{any::Any, error::Error, fmt, path::PathBuf, sync::Arc};

#[derive(Debug)]
pub enum SAMLineError {
    Format(SAMFormatException),
    Record(SAMRecordError),
    NullPointer(String),
    IllegalArgument(String),
}

impl SAMLineError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Format(e) => e.getClassName(),
            Self::Record(e) => e.className(),
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::Format(e) => e.getMessage().unwrap_or(""),
            Self::Record(e) => e.getMessage(),
            Self::NullPointer(s) | Self::IllegalArgument(s) => s,
        }
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Format(e) => e.getCause(),
            _ => None,
        }
    }
}
impl From<SAMRecordError> for SAMLineError {
    fn from(e: SAMRecordError) -> Self {
        Self::Record(e)
    }
}
impl From<SAMAttributeError> for SAMLineError {
    fn from(e: SAMAttributeError) -> Self {
        Self::Record(e.into())
    }
}
impl fmt::Display for SAMLineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl Error for SAMLineError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.getCause()
    }
}

type LineResult<T> = Result<T, SAMLineError>;
type Factory = Arc<dyn Fn(Arc<SAMFileHeader>) -> SAMRecord + Send + Sync>;
type Reader = Arc<dyn Any + Send + Sync>;
type ParsedText<'s> = (SAMRecord, Option<(usize, [&'s str; 11])>);

#[derive(Clone)]
pub struct SAMLineParser {
    header: Arc<SAMFileHeader>,
    factory: Factory,
    stringency: ValidationStringency,
    reader: Option<Reader>,
    file: Option<PathBuf>,
    field: Option<SamFlagField>,
}

impl SAMLineParser {
    pub fn new(header: impl Into<Arc<SAMFileHeader>>) -> Self {
        Self::withSource(header, None, None)
    }
    pub fn withSource(
        header: impl Into<Arc<SAMFileHeader>>,
        reader: Option<Reader>,
        file: Option<PathBuf>,
    ) -> Self {
        Self {
            header: header.into(),
            factory: Arc::new(SAMRecord::for_text_line),
            stringency: ValidationStringency::DEFAULT_STRINGENCY,
            reader,
            file,
            field: None,
        }
    }
    pub fn withStringency(
        header: impl Into<Arc<SAMFileHeader>>,
        stringency: ValidationStringency,
    ) -> Self {
        Self {
            stringency,
            ..Self::new(header)
        }
    }
    /// Checked constructor, including the three distinct missing-argument errors.
    pub fn withFactory(
        factory: Option<Factory>,
        stringency: impl Into<Option<ValidationStringency>>,
        header: impl Into<Option<Arc<SAMFileHeader>>>,
        reader: Option<Reader>,
        file: Option<PathBuf>,
    ) -> LineResult<Self> {
        let factory = factory
            .ok_or_else(|| SAMLineError::NullPointer("The SamRecordFactory must be set".into()))?;
        let stringency = stringency.into().ok_or_else(|| {
            SAMLineError::NullPointer("The validationStringency must be set".into())
        })?;
        let header = header
            .into()
            .ok_or_else(|| SAMLineError::NullPointer("The mFileHeader must be set".into()))?;
        Ok(Self {
            header,
            factory,
            stringency,
            reader,
            file,
            field: None,
        })
    }
    pub fn getFileHeader(&self) -> &SAMFileHeader {
        &self.header
    }
    pub fn getValidationStringency(&self) -> ValidationStringency {
        self.stringency
    }
    pub fn withSamFlagField(
        &mut self,
        field: impl Into<Option<SamFlagField>>,
    ) -> LineResult<&mut Self> {
        let field = field
            .into()
            .ok_or_else(|| SAMLineError::IllegalArgument("Sam flag field was null".into()))?;
        self.field = Some(field);
        Ok(self)
    }
    pub fn parseLine(&self, line: &str) -> LineResult<SAMRecord> {
        self.parseLineAt(line, -1)
    }
    pub fn parseLineAt(&self, line: &str, lineNumber: i32) -> LineResult<SAMRecord> {
        self.parseLineWithWarnings(line, lineNumber, |warning| crate::err_println!("{warning}"))
    }
    // Equivalence: EQH-TEXT-LINES
    // Only the final renderer uses this path. Every tag must be in the
    // exact byte spelling and key order produced by the ordinary writer.
    // Keep the entire original line for file and line-number diagnostics.
    pub(super) fn parse_final_text<'s>(
        &self,
        line: &'s str,
        number: i32,
    ) -> LineResult<ParsedText<'s>> {
        let Some((required, group, start)) = Self::canonical_text_tail(line) else {
            return self.parseLineAt(line, number).map(|r| (r, None));
        };
        let mut context = Line {
            parser: self,
            line,
            number,
            warn: &mut |message| crate::err_println!("{message}"),
        };
        // For a text-only record, validation consults RG after checking
        // placement. CG, arrays, duplicates and all non-scalar tags fell
        // back before this point. Run the original validation in full.
        let mut record = context.parse_fields(required, group.into_iter())?;
        if group.is_some() {
            record.tryClearAttributes()?;
        }
        Ok((record, Some((start, required))))
    }

    // Equivalence: EQH-TEXT-LINES
    // A final, text-only consumer can reuse the original line when its
    // spelling and every validation outcome are determined by the fields
    // below. No user factory, source hook or custom flag syntax is involved.
    // A non-match always leaves the complete line for the regular parser.
    pub(super) fn canonical_mapped_pair(&self, line: &str) -> Option<()> {
        use super::SAMFlag::*;
        fn decimal(field: &str) -> Option<i32> {
            if field.starts_with('+')
                || field.starts_with("-0")
                || (field.starts_with('0') && field.len() > 1)
            {
                return None;
            }
            field.parse().ok()
        }

        if self.field.is_some() || self.reader.is_some() {
            return None;
        }
        let (fields, group, _) = Self::canonical_text_tail(line)?;
        let [name, flags, reference, pos, mapq, cigar, mate, mpos, size, seq, qual] = fields;
        if mate != "="
            || matches!(reference, "*" | "=")
            || name.len() > 254
            || name == "*"
            || !name.bytes().all(|b| b.is_ascii_graphic() && b != b'@')
            || !reference.bytes().all(|b| b.is_ascii_graphic())
        {
            return None;
        }
        // Both ends are primary, mapped, paired and on the same reference.
        let required = READ_PAIRED.intValue() | PROPER_PAIR.intValue();
        let allowed = required
            | READ_REVERSE_STRAND.intValue()
            | MATE_REVERSE_STRAND.intValue()
            | FIRST_OF_PAIR.intValue()
            | SECOND_OF_PAIR.intValue()
            | DUPLICATE_READ.intValue();
        let flags = decimal(flags)?;
        if flags & required != required
            || flags & !allowed != 0
            || FIRST_OF_PAIR.isSet(flags) == SECOND_OF_PAIR.isSet(flags)
            || READ_REVERSE_STRAND.isSet(flags) == MATE_REVERSE_STRAND.isSet(flags)
            || !(0..=255).contains(&decimal(mapq)?)
            || decimal(size)? == i32::MIN
        {
            return None;
        }

        // Exclude aliases, inconsistent dictionary indices, stale lengths
        // and out-of-bounds intervals. A single positive M of the exact read
        // length is a valid CIGAR and contributes just one alignment block.
        let entry = self.header.getSequence(reference)?;
        let index = self.header.getSequenceIndex(reference);
        let contig_len = entry.getSequenceLength();
        let pos = decimal(pos)?;
        let mate_pos = decimal(mpos)?;
        let len = decimal(cigar.strip_suffix('M')?)?;
        if index < 0
            || entry.getSequenceIndex() != index
            || entry.getSequenceName() != Some(reference)
            || !std::ptr::eq(self.header.getSequenceByIndex(index)?, entry)
            || !(1..=contig_len).contains(&mate_pos)
            || pos <= 0
            || !(1..=0x0fff_ffff).contains(&len)
            || pos.checked_add(len - 1)? > contig_len
            || len as usize != seq.len()
            || seq.len() != qual.len()
        {
            return None;
        }
        // canonical_text_tail has checked key order, scalar spelling, RG
        // type and the absence of CG and duplicate keys.
        if let Some(rg) = group {
            self.header.getReadGroup(&rg[5..])?;
        }
        let bases = seq.bytes().fold(true, |ok, b| {
            ok & matches!(b, b'A' | b'C' | b'G' | b'T' | b'N')
        });
        let scores = qual
            .bytes()
            .fold(true, |ok, b| ok & (33..=126).contains(&b));
        (bases && scores && qual != "*").then_some(())
    }

    // Equivalence: EQH-TEXT-LINES
    fn canonical_text_tail(line: &str) -> Option<([&str; 11], Option<&str>, usize)> {
        let mut required = [""; 11];
        let mut tabs = memchr::memchr_iter(b'\t', line.as_bytes());
        let mut start = 0;
        for field in &mut required {
            let end = tabs.next()?;
            if start == end {
                return None;
            }
            *field = &line[start..end];
            start = end + 1;
        }
        let tail = start - 1;
        let mut previous = 0;
        let mut group = None;
        for (i, end) in tabs.chain(std::iter::once(line.len())).enumerate() {
            if i >= 13 {
                return None;
            }
            let field = &line[start..end];
            let &[a, b, b':', kind, b':', ..] = field.as_bytes() else {
                return None;
            };
            let key = i16::from_le_bytes([a, b]);
            if !a.is_ascii_alphabetic()
                || !b.is_ascii_alphanumeric()
                || key <= previous
                || [a, b] == *b"CG"
            {
                return None;
            }
            previous = key;
            let value = &field[5..];
            match kind {
                b'i' => {
                    if value.starts_with('+')
                        || value.starts_with("-0")
                        || (value.starts_with('0') && value.len() != 1)
                    {
                        return None;
                    }
                    value.parse::<i32>().ok()?;
                }
                b'Z' if !value.is_empty() && value.is_ascii() => {}
                _ => return None,
            }
            if [a, b] == *b"RG" {
                if kind != b'Z' {
                    return None;
                }
                group = Some(field);
            }
            start = end + 1;
        }
        Some((required, group, tail))
    }

    /// Route lenient line diagnostics to a caller-provided sink. Strict
    /// failures retain the original line and its optional path and number.
    pub fn parseLineWithWarnings(
        &self,
        line: &str,
        lineNumber: i32,
        mut warn: impl FnMut(&str),
    ) -> LineResult<SAMRecord> {
        let mut context = Line {
            parser: self,
            line,
            number: lineNumber,
            warn: &mut warn,
        };
        context.parse()
    }
}

struct Line<'a> {
    parser: &'a SAMLineParser,
    line: &'a str,
    number: i32,
    warn: &'a mut dyn FnMut(&str),
}
impl Line<'_> {
    fn message(&self, reason: &str) -> String {
        let path = self
            .parser
            .file
            .as_ref()
            .map_or_else(String::new, |p| format!("File {}; ", p.display()));
        let number = if self.number <= 0 {
            "unknown".to_owned()
        } else {
            self.number.to_string()
        };
        format!(
            "Error parsing text SAM file. {reason}; {path}Line {number}\nLine: {}",
            self.line
        )
    }
    fn fatal(&self, reason: &str) -> SAMLineError {
        SAMLineError::Format(SAMFormatException::withMessage(self.message(reason)))
    }
    fn report(&mut self, reason: &str, cause: Option<SAMFormatException>) -> LineResult<()> {
        match self.parser.stringency {
            ValidationStringency::STRICT => {
                let message = self.message(reason);
                return Err(SAMLineError::Format(match cause {
                    Some(e) => SAMFormatException::withMessageAndCause(message, e),
                    None => SAMFormatException::withMessage(message),
                }));
            }
            ValidationStringency::LENIENT => {
                let message = self.message(reason);
                (self.warn)("Ignoring SAM validation error due to lenient parsing:");
                (self.warn)(&message);
            }
            ValidationStringency::SILENT => (),
        }
        Ok(())
    }
    fn problem(&mut self, reason: &str) -> LineResult<()> {
        self.report(reason, None)
    }

    fn number(&self, field: &str, name: &str) -> LineResult<i32> {
        FormatUtil::new()
            .parseInt(field)
            .map_err(|_| self.fatal(&format!("Non-numeric value in {name} column")))
    }
    fn flags(&self, field: &str) -> LineResult<i32> {
        let result = match self.parser.field {
            Some(expected) => expected.parse(field),
            None => SamFlagField::parseDefault(field),
        };
        result.map_err(|error| match error {
            SamFlagFieldError::NumberFormat(_) => self.fatal("Non-numeric value in FLAG column"),
            SamFlagFieldError::Format(e) => {
                let message = self.message(&format!("Error in FLAG column: {e}"));
                SAMLineError::Format(SAMFormatException::withMessageAndCause(message, e))
            }
        })
    }
    fn checkReference(&mut self, name: &str, field: &str) -> LineResult<()> {
        if name == "=" {
            if field == "MRNM" {
                return Ok(());
            }
            self.problem(&format!("= is not a valid value for {field} field."))?;
        }
        let h = &self.parser.header;
        if !h.getSequenceDictionary().isEmpty() && h.getSequence(name).is_none() {
            self.problem(&format!("{field} '{name}' not found in any SQ record"))?;
        }
        Ok(())
    }
    fn readPlacement(
        &mut self,
        r: &mut SAMRecord,
        name: &str,
        pos: &str,
        mapq: &str,
        cigar: &str,
    ) -> LineResult<()> {
        if name != "*" {
            let name = SAMSequenceRecord::truncateSequenceName(name);
            self.checkReference(name, "RNAME")?;
            r.setReferenceName(name)?;
        } else if !r.getReadUnmappedFlag() {
            self.problem("RNAME is not specified but flags indicate mapped")?;
        }
        let pos = self.number(pos, "POS")?;
        let mapq = self.number(mapq, "MAPQ")?;
        if r.getReferenceName() != "*" {
            if pos == 0 {
                self.problem("POS must be non-zero if RNAME is specified")?;
            }
            if !r.getReadUnmappedFlag() && cigar == "*" {
                self.problem("CIGAR must not be '*' if RNAME is specified")?;
            }
        } else {
            if pos != 0 {
                self.problem("POS must be zero if RNAME is not specified")?;
            }
            if mapq != 0 {
                self.problem("MAPQ must be zero if RNAME is not specified")?;
            }
            if cigar != "*" {
                self.problem("CIGAR must be '*' if RNAME is not specified")?;
            }
        }
        r.setAlignmentStart(pos);
        r.setMappingQuality(mapq);
        r.setCigarString(cigar);
        Ok(())
    }
    fn matePlacement(
        &mut self,
        r: &mut SAMRecord,
        mate: &str,
        pos: &str,
        isize: &str,
    ) -> LineResult<()> {
        if mate == "*" {
            if r.getReadPairedFlag() && !r.getMateUnmappedFlag()? {
                self.problem("MRNM not specified but flags indicate mate mapped")?;
            }
        } else {
            if !r.getReadPairedFlag() {
                self.problem("MRNM specified but flags indicate unpaired")?;
            }
            let mate = SAMSequenceRecord::truncateSequenceName(mate);
            self.checkReference(mate, "MRNM")?;
            if mate == "=" {
                r.set_mate_reference_from_read()?;
            } else {
                r.setMateReferenceName(mate)?;
            }
        }
        let pos = self.number(pos, "MPOS")?;
        let isize = self.number(isize, "ISIZE")?;
        if r.getMateReferenceName() != "*" {
            if pos == 0 {
                self.problem("MPOS must be non-zero if MRNM is specified")?;
            }
        } else {
            if pos != 0 {
                self.problem("MPOS must be zero if MRNM is not specified")?;
            }
            if isize != 0 {
                self.problem("ISIZE must be zero if MRNM is not specified")?;
            }
        }
        r.setMateAlignmentStart(pos);
        r.setInferredInsertSize(isize);
        Ok(())
    }
    // Equivalence: EQH-TEXT-FIELDS
    fn readData(&mut self, r: &mut SAMRecord, bases: &str, qualities: &str) -> LineResult<()> {
        if bases == SAMRecord::NULL_SEQUENCE_STRING {
            // The parser calls setReadBases for the sentinel. A factory can
            // supply a BAM record whose original read length is cached.
            r.setReadBases(Vec::new());
        } else if bases.bytes().fold(true, |valid, b| {
            valid & matches!(b, b'A' | b'C' | b'G' | b'T' | b'N')
        }) {
            // The common alphabet is already valid and normalized. Copy
            // only once, keeping the array semantics of setReadString.
            r.setReadBasesArray(bases.as_bytes().to_vec());
        } else {
            if !bases.bytes().all(|b| {
                matches!(
                    b.to_ascii_uppercase(),
                    b'A' | b'C'
                        | b'M'
                        | b'G'
                        | b'R'
                        | b'S'
                        | b'V'
                        | b'T'
                        | b'W'
                        | b'Y'
                        | b'H'
                        | b'K'
                        | b'D'
                        | b'B'
                        | b'N'
                        | b'.'
                        | b'='
                )
            }) {
                self.problem("Invalid character in read bases")?;
            }
            r.setReadString(bases);
        }
        if qualities != "*" {
            if bases == "*" {
                self.problem("QUAL should not be specified if SEQ is not specified")?;
            }
            // getReadString() renders an empty sequence as one asterisk.
            let length = r.getReadLength().max(1) as usize;
            let quality_length = if qualities.is_ascii() {
                qualities.len()
            } else {
                qualities.encode_utf16().count()
            };
            if length != quality_length {
                self.problem("length(QUAL) != length(SEQ)")?;
            }
        }
        r.setBaseQualityString(qualities)?;
        Ok(())
    }

    // Equivalence: EQH-TEXT-FIELDS
    // Preflight and split short records once. Any empty field, final tab or
    // overflow of the scratch space goes through the original diagnostics.
    fn short_fields<'s>(text: &'s str, fields: &mut [&'s str; 24]) -> Option<usize> {
        let mut start = 0;
        let mut n = 0;
        for end in memchr::memchr_iter(b'\t', text.as_bytes()) {
            if start == end || n == fields.len() - 1 {
                return None;
            }
            fields[n] = &text[start..end];
            n += 1;
            start = end + 1;
        }
        if start == text.len() {
            return None;
        }
        fields[n] = &text[start..];
        Some(n + 1)
    }

    // Equivalence: EQH-TEXT-FIELDS
    fn parse(&mut self) -> LineResult<SAMRecord> {
        const MAX_FIELDS: usize = 10_000;
        const REQUIRED: usize = 11;
        let mut short = [""; 24];
        if let Some(n) = Self::short_fields(self.line, &mut short) {
            if let Some((required, optional)) = short[..n].split_first_chunk::<REQUIRED>() {
                return self.parse_fields(*required, optional.iter().copied());
            }
        }
        // StringUtil.split discards exactly one empty trailing token and
        // ignores tokens past the capacity of the Java field array.
        let mut fields = self.line.split_terminator('\t').take(MAX_FIELDS);
        let mut required = [""; REQUIRED];
        for field in &mut required {
            *field = fields
                .next()
                .ok_or_else(|| self.fatal("Not enough fields"))?;
        }
        // Check the field limit before reporting empty columns, as in Java.
        // SILENT ignores both diagnostics, but still honors the same field cap.
        if self.parser.stringency != ValidationStringency::SILENT {
            let mut count = REQUIRED;
            let mut has_empty = required.contains(&"");
            for value in fields.clone() {
                count += 1;
                has_empty |= value.is_empty();
            }
            if count == MAX_FIELDS {
                self.problem("Too many fields in SAM text record.")?;
            }
            if has_empty {
                for (i, value) in required.iter().copied().chain(fields.clone()).enumerate() {
                    if value.is_empty() {
                        self.problem(&format!("Empty field at position {i} (zero-based)"))?;
                    }
                }
            }
        }
        self.parse_fields(required, fields)
    }

    fn parse_fields<'s>(
        &mut self,
        required: [&'s str; 11],
        fields: impl Iterator<Item = &'s str>,
    ) -> LineResult<SAMRecord> {
        let [qname, flag, rname, pos, mapq, cigar, mrnm, mpos, isize, bases, qualities] = required;
        let p = self.parser;
        let mut r = (p.factory)(p.header.clone());
        r.setValidationStringency(p.stringency);
        if let Some(reader) = &p.reader {
            r.setFileSource(Arc::new(SAMFileSource::new(Some(reader.clone()), None)));
        }
        r.setHeader(p.header.clone())?;
        r.setReadName(qname);
        r.setFlags(self.flags(flag)?);
        self.readPlacement(&mut r, rname, pos, mapq, cigar)?;
        self.matePlacement(&mut r, mrnm, mpos, isize)?;
        self.readData(&mut r, bases, qualities)?;
        let codec = TextTagCodec::new();
        let mut fields = fields.peekable();
        r.take_sorted_text_tags(&codec, &mut fields);
        for field in fields {
            if let Some((key, value)) = codec.simple_record_tag(field) {
                r.setAttributeWithSign(key, Some(value), false)?;
                continue;
            }
            match codec.decode_for_record(field) {
                Ok((key, flagged)) => {
                    r.setAttributeWithSign(key, Some(flagged.value), flagged.isUnsignedArray)?;
                }
                Err(e) => self.report(&e.to_string(), Some(e))?,
            }
        }
        if p.stringency != ValidationStringency::SILENT {
            if let Some(errors) = r.isValid()? {
                for error in errors {
                    self.problem(error.getMessage().unwrap_or("null"))?;
                }
            }
        }
        Ok(r)
    }
}
