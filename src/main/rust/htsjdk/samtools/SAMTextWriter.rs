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

//! SAM text output with the same flag formats and field order as HTSJDK.
//! Byte streams use the low byte of each UTF-16 unit. A character writer
//! represents the resulting text as UTF-8 instead.
#![allow(non_snake_case)]

use super::{
    util::AsciiWriter, SAMFileHeader, SAMFileWriterImpl, SAMRecord, SAMRecordError, SAMWriterError,
    SAMWriterSink, SamFlagField,
};
use crate::htsjdk::samtools::util::closed;
use std::{
    fs::File,
    io::{self, Write},
    path::Path,
};

type Result<T> = std::result::Result<T, SAMWriterError>;

/// Borrow a Vec or a file as the output to retain access after close.
pub type SAMTextWriter<W = io::Sink> = SAMFileWriterImpl<SAMTextOutput<W>>;

enum Writer<W: Write> {
    Ascii(AsciiWriter<W>),
    Text(Option<W>),
}

pub struct SAMTextOutput<W: Write> {
    writer: Writer<W>,
    filename: Option<String>,
    flags: SamFlagField,
    // The text of one record. It is kept for its memory.
    line: Vec<u8>,
}

fn field(value: Option<SamFlagField>) -> Result<SamFlagField> {
    value.ok_or_else(|| SAMRecordError::IllegalArgument("Sam flag field was null".into()).into())
}

impl<W: Write> SAMFileWriterImpl<SAMTextOutput<W>> {
    pub fn new(stream: W) -> Self {
        Self::fromOutputStream(stream)
    }
    pub fn fromOutputStream(stream: W) -> Self {
        Self::withSink(SAMTextOutput {
            writer: Writer::Ascii(AsciiWriter::new(stream)),
            filename: None,
            flags: SamFlagField::DECIMAL,
            line: Vec::new(),
        })
    }
    pub fn withFlagField(stream: W, flags: impl Into<Option<SamFlagField>>) -> Result<Self> {
        Ok(Self::withSink(SAMTextOutput {
            writer: Writer::Ascii(AsciiWriter::new(stream)),
            filename: None,
            flags: field(flags.into())?,
            line: Vec::new(),
        }))
    }
    pub(super) fn with_file_output(stream: W, flags: SamFlagField) -> Self {
        let mut writer = AsciiWriter::new(stream);
        writer.discard_pending_on_drop();
        Self::withSink(SAMTextOutput {
            writer: Writer::Ascii(writer),
            filename: None,
            flags,
            line: Vec::new(),
        })
    }
    pub fn fromWriter(writer: W) -> Self {
        Self::withSink(SAMTextOutput {
            writer: Writer::Text(Some(writer)),
            filename: None,
            flags: SamFlagField::DECIMAL,
            line: Vec::new(),
        })
    }
    pub fn fromWriterWithFlagField(
        writer: W,
        flags: impl Into<Option<SamFlagField>>,
    ) -> Result<Self> {
        Ok(Self::withSink(SAMTextOutput {
            writer: Writer::Text(Some(writer)),
            filename: None,
            flags: field(flags.into())?,
            line: Vec::new(),
        }))
    }
    pub fn writeAlignmentRef(&mut self, record: &SAMRecord) -> Result<()> {
        self.getWriter().line(record)
    }
}
impl SAMFileWriterImpl<SAMTextOutput<File>> {
    pub fn fromFile(file: impl AsRef<Path>) -> Result<Self> {
        Self::fromFileWithFlagField(file, SamFlagField::DECIMAL)
    }
    pub fn fromFileWithFlagField(
        file: impl AsRef<Path>,
        flags: impl Into<Option<SamFlagField>>,
    ) -> Result<Self> {
        let flags = field(flags.into())?;
        let file = file.as_ref();
        let path = crate::htsjdk::samtools::util::IOUtil::displayPath(file);
        let stream = File::create(file)?;
        Ok(Self::withSink(SAMTextOutput {
            writer: Writer::Ascii(AsciiWriter::new(stream)),
            filename: Some(path.to_string_lossy().into_owned()),
            flags,
            line: Vec::new(),
        }))
    }
}
impl SAMFileWriterImpl<SAMTextOutput<io::Sink>> {
    /// Return one alignment with decimal flags and no trailing newline.
    pub fn getSAMString(record: &SAMRecord) -> Result<String> {
        // Java uses StringWriter here, which appends literal "null" for
        // absent strings. File writers retain their own error handling.
        Ok(record.getSAMString()?)
    }
}

impl<W: Write> SAMTextOutput<W> {
    pub fn writeString(&mut self, text: &str) -> io::Result<()> {
        match &mut self.writer {
            Writer::Ascii(writer) => writer.writeString(text),
            Writer::Text(out) => out.as_mut().ok_or_else(closed)?.write_all(text.as_bytes()),
        }
    }
    pub fn flush(&mut self) -> io::Result<()> {
        match &mut self.writer {
            Writer::Ascii(writer) => writer.flush(),
            Writer::Text(out) => out.as_mut().ok_or_else(closed)?.flush(),
        }
    }
    pub fn close(&mut self) -> io::Result<()> {
        match &mut self.writer {
            Writer::Ascii(writer) => writer.close(),
            Writer::Text(out) => {
                if let Some(writer) = out.as_mut() {
                    writer.flush()?;
                }
                *out = None;
                Ok(())
            }
        }
    }
    // Equivalence: EQH-RECORD-TEXT
    /// Java writes one field after the other. So after an error the fields before it are written.
    fn line(&mut self, r: &SAMRecord) -> Result<()> {
        let mut line = std::mem::take(&mut self.line);
        line.clear();
        let low_bytes = matches!(self.writer, Writer::Ascii(_));
        let flags = self.flags;
        let result = r.append_line(&mut line, None, low_bytes, |line| {
            line.extend_from_slice(flags.format(r.getFlags())?.as_bytes());
            Ok(())
        });
        if result.is_ok() {
            line.push(b'\n');
        }
        let written = match std::str::from_utf8(&line) {
            Ok("") => Ok(()),
            Ok(text) => self.writeString(text),
            Err(error) => Err(io::Error::new(io::ErrorKind::InvalidData, error)),
        };
        self.line = line;
        written?;
        result
    }
}
impl<W: Write> SAMWriterSink for SAMTextOutput<W> {
    fn writeAlignment(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        self.line(alignment)
    }
    fn writeHeader(&mut self, text: &str) -> Result<()> {
        Ok(self.writeString(text)?)
    }
    fn writeHeaderRecord(&mut self, header: &SAMFileHeader) -> Result<()> {
        self.writeString(&header.getSAMString())?;
        Ok(self.flush()?)
    }
    fn finish(&mut self) -> Result<()> {
        Ok(self.close()?)
    }
    fn getFilename(&self) -> Option<&str> {
        self.filename.as_deref()
    }
}
