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

pub struct SAMTextReader<'a> {
    input: Option<BufferedLineReader<Box<dyn Read + 'a>>>,
    factory: Factory,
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
        policy: ValidationStringency,
        factory: Factory,
    ) -> Result<Self> {
        let input: Box<dyn Read + 'a> = Box::new(input);
        let mut input = BufferedLineReader::new(input);
        let mut codec = SAMTextHeaderCodec::new();
        codec
            .setValidationStringency(policy)
            .map_err(Error::illegal_argument)?;
        let header = Arc::new(codec.decode(&mut input, None)?);
        let line = input.readLine()?;
        Ok(Self {
            input: Some(input),
            factory,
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
        policy: ValidationStringency,
        factory: Factory,
    ) -> Result<Self> {
        let mut reader = Self::new(input, policy, factory)?;
        reader.file = Some(file.into());
        Ok(reader)
    }
    pub fn enableFileSource(&mut self, reader: Option<Identity>, enabled: bool) {
        self.source = if enabled { reader } else { None };
    }
    pub fn enableIndexCaching(&mut self, _enabled: bool) -> Result<()> {
        Err(Error::Unsupported(Some(
            "Cannot enable index caching for a SAM text reader",
        )))
    }
    pub fn enableIndexMemoryMapping(&mut self, _enabled: bool) -> Result<()> {
        Err(Error::Unsupported(Some(
            "Cannot enable index memory mapping for a SAM text reader",
        )))
    }
    pub fn enableCrcChecking(&mut self, _enabled: bool) {}
    pub fn setSAMRecordFactory(&mut self, factory: Factory) {
        self.factory = factory;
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
    pub fn hasBrowseableIndex(&mut self) -> Result<bool> {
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
    pub fn getIterator(&mut self) -> Result<SAMTextRecordIterator<'_, 'a>> {
        if self.input.is_none() {
            return Err(Error::illegal_state("File reader is closed"));
        }
        if self.issued {
            return Err(Error::illegal_state("Iteration in progress"));
        }
        let factory = self.factory.clone();
        let parser = SAMLineParser::withFactory(
            Some(Arc::new(move |header| {
                factory.createSAMRecord(Some(header))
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
        let result = self.parser.parseLineAt(&line, input.getLineNumber());
        // The finally block in RecordIterator.next advances even if a strict
        // parse failed. A caller can catch that error and continue reading.
        self.reader.line = input.readLine()?;
        Ok(result?)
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
