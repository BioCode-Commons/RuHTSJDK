/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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

//! Text dictionary header and sequence lines. The caller owns flushing and
//! closing the supplied writer, as for Java's on-the-fly dictionary codec.
#![allow(non_snake_case)]

use super::{
    util::LineReader, SAMFileHeader, SAMHeaderError, SAMSequenceDictionary, SAMSequenceRecord,
    SAMTextHeaderCodec, ValidationStringency,
};
use std::io::{self, Write};
use std::sync::Mutex;

pub struct SAMSequenceDictionaryCodec<W: Write> {
    writer: Option<W>,
    codec: SAMTextHeaderCodec,
    // Preserve the shared decode API without retaining the full dictionary.
    header_attributes: Mutex<Vec<(String, String)>>,
}
impl SAMSequenceDictionaryCodec<io::Sink> {
    pub fn forDecoding() -> Self {
        Self {
            writer: None,
            header_attributes: Mutex::default(),
            codec: SAMTextHeaderCodec::new(),
        }
    }
}
impl<W: Write> SAMSequenceDictionaryCodec<W> {
    pub fn new(writer: W) -> Self {
        Self {
            writer: Some(writer),
            header_attributes: Mutex::new(SAMFileHeader::new().getAttributes().to_vec()),
            codec: SAMTextHeaderCodec::new(),
        }
    }
    pub fn intoWriter(self) -> Option<W> {
        self.writer
    }
    fn line(&mut self, value: &str) -> io::Result<()> {
        let writer = self.writer.as_mut().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "writer couldn't be null")
        })?;
        writer.write_all(value.as_bytes())?;
        writer.write_all(b"\n")
    }
    pub fn encodeSequenceRecord(&mut self, record: &SAMSequenceRecord) -> io::Result<()> {
        self.line(&record.getSAMString())
    }
    pub fn encodeHeaderLine(&mut self, keep_existing: bool) -> io::Result<()> {
        let attributes = self
            .header_attributes
            .get_mut()
            .unwrap_or_else(|e| e.into_inner());
        let line = SAMTextHeaderCodec::headerLineFromAttributes(attributes, keep_existing);
        self.line(&line)
    }
    pub fn decode(
        &self,
        reader: &mut impl LineReader,
        source: Option<&str>,
    ) -> Result<SAMSequenceDictionary, SAMHeaderError> {
        let mut header = SAMFileHeader::new();
        let result =
            self.codec
                .decodeInto(reader, source, |s| crate::err_println!("{s}"), &mut header);
        if self.writer.is_some() {
            // Java installs a fresh header before reading the first line.
            // A bad @SQ after a valid @HD still leaves that @HD visible.
            let mut attributes = self
                .header_attributes
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            header.getAttributes().clone_into(&mut attributes);
        }
        result?;
        Ok(std::mem::take(header.getSequenceDictionaryMut()))
    }
    pub fn encode(&mut self, dictionary: &SAMSequenceDictionary) -> io::Result<()> {
        self.encodeHeaderLine(false)?;
        for record in dictionary.getSequences() {
            self.encodeSequenceRecord(record)?;
        }
        Ok(())
    }
    pub fn setValidationStringency(
        &mut self,
        policy: impl Into<Option<ValidationStringency>>,
    ) -> Result<(), &'static str> {
        self.codec.setValidationStringency(policy)
    }
}
