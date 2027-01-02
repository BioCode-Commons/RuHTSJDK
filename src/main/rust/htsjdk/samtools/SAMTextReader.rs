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

//! Sequential SAM text input. A reader issues one iterator over its remaining
//! lines. Closing that iterator closes the input but preserves the header.
#![allow(non_snake_case)]

use super::{
    util::{BufferedLineReader, CloseableIterator, IteratorError},
    BAMFileSpan, BAMIndex, BAMReaderIndex, QueryInterval, SAMFileHeader, SAMLineParser, SAMRecord,
    SAMRecordFactory, SAMTextHeaderCodec, SamReaderError as Error, SamReaderType,
    ValidationStringency,
};
use std::{any::Any, io::Read, path::PathBuf, sync::Arc};

type Result<T> = std::result::Result<T, Error>;
type Factory = Arc<dyn SAMRecordFactory + Send + Sync>;
type Identity = Arc<dyn Any + Send + Sync>;
type AdvancedRecord = (SAMRecord, String, Option<(usize, bool)>);

pub struct SAMTextReader<'a> {
    input: Option<BufferedLineReader<Box<dyn Read + 'a>>>,
    factory: Option<Factory>,
    file: Option<PathBuf>,
    source: Option<Identity>,
    header: Arc<SAMFileHeader>,
    line: Option<String>,
    policy: ValidationStringency,
    issued: bool,
}
impl<'a> SAMTextReader<'a> {
    pub fn new(
        input: impl Read + 'a,
        policy: impl Into<Option<ValidationStringency>>,
        factory: Factory,
    ) -> Result<Self> {
        let input: Box<dyn Read + 'a> = Box::new(input);
        let mut input = BufferedLineReader::new(input);
        let mut codec = SAMTextHeaderCodec::new();
        codec
            .setValidationStringency(policy)
            .map_err(Error::illegal_argument)?;
        let policy = codec.validationStringency();
        let header = Arc::new(codec.decode(&mut input, None)?);
        let line = input.readLine()?;
        Ok(Self {
            input: Some(input),
            factory: Some(factory),
            file: None,
            source: None,
            header,
            line,
            policy,
            issued: false,
        })
    }
    /// The upstream file constructor assigns the path after parsing the
    /// header. Only record diagnostics include the supplied file name.
    pub fn withFile(
        input: impl Read + 'a,
        file: impl Into<PathBuf>,
        policy: impl Into<Option<ValidationStringency>>,
        factory: Factory,
    ) -> Result<Self> {
        let mut reader = Self::new(input, policy, factory)?;
        reader.file = Some(super::util::IOUtil::java_file(&file.into()));
        Ok(reader)
    }
    pub fn enableFileSource(&mut self, reader: Option<Identity>, enabled: bool) {
        self.source = if enabled { reader } else { None };
    }
    pub(crate) fn enableIndexCaching(&mut self, _enabled: bool) -> Result<()> {
        Err(Error::Unsupported(Some(
            "Cannot enable index caching for a SAM text reader",
        )))
    }
    pub(crate) fn enableIndexMemoryMapping(&mut self, _enabled: bool) -> Result<()> {
        Err(Error::Unsupported(Some(
            "Cannot enable index memory mapping for a SAM text reader",
        )))
    }
    pub(crate) fn enableCrcChecking(&mut self, _enabled: bool) {}
    pub(crate) fn setSAMRecordFactory(&mut self, factory: Factory) {
        self.factory = Some(factory);
    }
    // Only the reader factory knows when it installed the built-in factory.
    pub(super) fn use_builtin_text_records(&mut self) {
        self.factory = None;
    }
    pub const fn r#type(&self) -> SamReaderType {
        SamReaderType::SAM_TYPE
    }
    pub const fn isQueryable(&self) -> bool {
        false
    }
    pub const fn hasIndex(&self) -> bool {
        false
    }
    pub fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        Err(Error::Unsupported(None))
    }
    pub(crate) fn hasBrowseableIndex(&mut self) -> Result<bool> {
        Ok(false)
    }
    pub fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        Err(Error::Unsupported(None))
    }
    pub fn close(&mut self) {
        if let Some(mut input) = self.input.take() {
            input.close();
        }
    }
    pub(crate) fn sharedFileHeader(&self) -> Arc<SAMFileHeader> {
        self.header.clone()
    }
    pub fn getFileHeader(&self) -> &SAMFileHeader {
        &self.header
    }
    pub fn getValidationStringency(&self) -> ValidationStringency {
        self.policy
    }
    pub fn setValidationStringency(&mut self, policy: ValidationStringency) {
        self.policy = policy;
    }
    pub(super) fn can_render_lines(&self) -> bool {
        self.factory.is_none() && self.source.is_none()
    }

    pub fn getIterator(&mut self) -> Result<SAMTextRecordIterator<'_, 'a>> {
        if self.input.is_none() {
            return Err(Error::illegal_state("File reader is closed"));
        }
        if self.issued {
            return Err(Error::illegal_state("Iteration in progress"));
        }
        let factory = self.factory.clone();
        let parser = SAMLineParser::withFactory(
            Some(Arc::new(move |header| match &factory {
                Some(factory) => factory.createSAMRecord(Some(header)),
                None => SAMRecord::for_text_line(header),
            })),
            self.policy,
            self.header.clone(),
            self.source.clone(),
            self.file.clone(),
        )?;
        self.issued = true;
        Ok(SAMTextRecordIterator {
            reader: self,
            parser,
        })
    }
    pub fn getIteratorForSpan(
        &mut self,
        _span: &BAMFileSpan,
    ) -> Result<SAMTextRecordIterator<'_, 'a>> {
        Err(Error::Unsupported(Some(
            "Cannot directly iterate over regions within SAM text files.",
        )))
    }
    pub fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan> {
        Err(Error::Unsupported(Some(
            "Cannot retrieve file pointers within SAM text files.",
        )))
    }
    pub fn querySequence(
        &mut self,
        _sequence: &str,
        _start: i32,
        _end: i32,
        _contained: bool,
    ) -> Result<SAMTextRecordIterator<'_, 'a>> {
        self.queryUnmapped()
    }
    pub fn query(
        &mut self,
        _intervals: &[QueryInterval],
        _contained: bool,
    ) -> Result<SAMTextRecordIterator<'_, 'a>> {
        self.queryUnmapped()
    }
    pub fn queryAlignmentStart(
        &mut self,
        _sequence: &str,
        _start: i32,
    ) -> Result<SAMTextRecordIterator<'_, 'a>> {
        self.queryUnmapped()
    }
    pub fn queryUnmapped(&mut self) -> Result<SAMTextRecordIterator<'_, 'a>> {
        Err(Error::Unsupported(Some("Cannot query SAM text files")))
    }
}

pub struct SAMTextRecordIterator<'reader, 'input> {
    reader: &'reader mut SAMTextReader<'input>,
    parser: SAMLineParser,
}
impl SAMTextRecordIterator<'_, '_> {
    pub fn hasNext(&self) -> bool {
        self.reader.line.is_some()
    }
    pub fn nextRecord(&mut self) -> Result<SAMRecord> {
        self.advance::<false>().map(|(record, _, _)| record)
    }

    // This is a terminal conversion. A record holding only the validated
    // group is never observable to callers, factory hooks or callbacks.
    pub(super) fn next_rendered(&mut self) -> Result<String> {
        if self.reader.can_render_lines() {
            if let (Some(input), Some(line)) =
                (self.reader.input.as_mut(), self.reader.line.as_deref())
            {
                if self.parser.canonical_mapped_pair(line).is_some() {
                    // Commit the replacement only after a successful read.
                    let next = input.readLine()?;
                    return Ok(std::mem::replace(&mut self.reader.line, next)
                        .expect("checked pending line"));
                }
            }
        }
        let (record, line, tail) = self.advance::<true>()?;
        if matches!(tail, Some((_, true))) {
            return Ok(line);
        }
        let mut rendered = record.getSAMString()?;
        if let Some((start, false)) = tail {
            rendered.push_str(&line[start..]);
        }
        Ok(rendered)
    }

    // Only a final, text-only read can reuse the input. The parser has
    // checked the complete record and proved the optional fields already
    // have their canonical spelling. Verify the eleven remaining columns
    // against the same getters used for a regular SAM string.
    fn matches_text_prefix(r: &SAMRecord, fields: [&str; 11]) -> Result<bool> {
        fn number(field: &str, expected: i32) -> bool {
            if field.starts_with('+')
                || field.starts_with("-0")
                || (field.starts_with('0') && field.len() > 1)
            {
                return false;
            }
            field.parse::<i32>() == Ok(expected)
        }
        let mate =
            if r.getReferenceName() != "*" && r.getReferenceName() == r.getMateReferenceName() {
                "="
            } else {
                r.getMateReferenceName()
            };
        if fields[0] != r.tryGetReadName()?.unwrap_or("null")
            || !number(fields[1], r.getFlags())
            || fields[2] != r.getReferenceName()
            || !number(fields[3], r.getAlignmentStart())
            || !number(fields[4], r.getMappingQuality())
            || fields[5] != r.tryGetCigarString()?.unwrap_or("null")
            || fields[6] != mate
            || !number(fields[7], r.getMateAlignmentStart())
            || !number(fields[8], r.getInferredInsertSize())
        {
            return Ok(false);
        }
        let sequence = fields[9].as_bytes();
        let quality = fields[10].as_bytes();
        if !matches!(r.tryGetBinaryAttributes(), Ok(None)) {
            return Ok(false);
        }
        match r.getReadBases() {
            Some([]) if sequence == b"*" => {}
            Some(bases) if bases.is_ascii() && sequence == bases => {}
            _ => return Ok(false),
        }
        Ok(match r.getBaseQualities() {
            Some([]) => quality == b"*",
            Some(q) if q.len() == quality.len() => {
                q.iter().zip(quality).fold(true, |same, (v, c)| {
                    same & (*v <= 93) & (v.wrapping_add(33) == *c)
                })
            }
            _ => false,
        })
    }

    fn advance<const RENDER: bool>(&mut self) -> Result<AdvancedRecord> {
        // The Java iterator still reports a pending line after close. Its
        // finally block cannot advance the closed reader and leaves that
        // line in place.
        if self.reader.line.is_some() && self.reader.input.is_none() {
            return Err(super::SAMRecordError::NullPointer(
                r#"Cannot invoke "htsjdk.samtools.util.BufferedLineReader.readLine()" because "this.mReader" is null"#.into(),
            ).into());
        }
        let line = self
            .reader
            .line
            .take()
            .ok_or_else(|| Error::illegal_state("Cannot call next() on exhausted iterator"))?;
        let input = self
            .reader
            .input
            .as_mut()
            .ok_or_else(|| Error::illegal_state("Reader is closed."))?;
        let result = if RENDER && self.reader.factory.is_none() && self.reader.source.is_none() {
            self.parser.parse_final_text(&line, input.getLineNumber())
        } else {
            self.parser
                .parseLineAt(&line, input.getLineNumber())
                .map(|record| (record, None))
        };
        // The finally block in RecordIterator.next advances even if a strict
        // parse failed. A caller can catch that error and continue reading.
        match input.readLine() {
            Ok(next) => self.reader.line = next,
            Err(error) => {
                // Java assigns mCurrentLine only after readLine succeeds.
                // A failed advance overrides any parser error, but the
                // current line must still be available for a caller retry.
                self.reader.line = Some(line);
                return Err(error.into());
            }
        }
        let (record, tail) = result?;
        // Reuse the parsed column boundaries only after advancing the input,
        // preserving the precedence of read errors over any getter failure.
        let tail = match tail {
            Some((start, fields)) => Some((start, Self::matches_text_prefix(&record, fields)?)),
            None => None,
        };
        Ok((record, line, tail))
    }
    pub fn close(&mut self) {
        self.reader.close();
    }
    pub fn remove(&self) -> std::result::Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Not supported: remove",
        )))
    }
}
impl Iterator for SAMTextRecordIterator<'_, '_> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        self.reader.line.as_ref()?;
        Some(self.nextRecord())
    }
}
impl CloseableIterator for SAMTextRecordIterator<'_, '_> {
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn close(&mut self) {
        Self::close(self)
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Self::remove(self)
    }
}
