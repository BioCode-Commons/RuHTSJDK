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
    util::AsciiWriter, SAMFileHeader, SAMFileWriterImpl, SAMRecord, SAMRecordError, SAMTag,
    SAMTagValue, SAMWriterError, SAMWriterSink, SamFlagField, TextTagCodec,
};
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
        })
    }
    pub fn withFlagField(stream: W, flags: impl Into<Option<SamFlagField>>) -> Result<Self> {
        Ok(Self::withSink(SAMTextOutput {
            writer: Writer::Ascii(AsciiWriter::new(stream)),
            filename: None,
            flags: field(flags.into())?,
        }))
    }
    pub(super) fn with_file_output(stream: W, flags: SamFlagField) -> Self {
        let mut writer = AsciiWriter::new(stream);
        writer.discard_pending_on_drop();
        Self::withSink(SAMTextOutput {
            writer: Writer::Ascii(writer),
            filename: None,
            flags,
        })
    }
    pub fn fromWriter(writer: W) -> Self {
        Self::withSink(SAMTextOutput {
            writer: Writer::Text(Some(writer)),
            filename: None,
            flags: SamFlagField::DECIMAL,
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
        let path = std::path::absolute(file)?;
        let stream = File::create(file)?;
        Ok(Self::withSink(SAMTextOutput {
            writer: Writer::Ascii(AsciiWriter::new(stream)),
            filename: Some(path.to_string_lossy().into_owned()),
            flags,
        }))
    }
}
impl SAMFileWriterImpl<SAMTextOutput<io::Sink>> {
    /// Return one alignment with decimal flags and no trailing newline.
    pub fn getSAMString(record: &SAMRecord) -> Result<String> {
        let mut bytes = Vec::new();
        SAMTextWriter::fromWriter(&mut bytes)
            .getWriter()
            .writeAlignmentNoNewline(record)?;
        String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e).into())
    }
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")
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
    fn tab(&mut self) -> io::Result<()> {
        self.writeString("\t")
    }
    fn required(&mut self, text: Option<&str>) -> Result<()> {
        let value = text.ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot invoke \"String.length()\" because \"str\" is null".into(),
            )
        })?;
        Ok(self.writeString(value)?)
    }
    fn writeAlignmentNoNewline(&mut self, r: &SAMRecord) -> Result<()> {
        self.required(r.getReadName())?;
        self.tab()?;
        self.writeString(&self.flags.format(r.getFlags())?)?;
        self.tab()?;
        self.writeString(r.getReferenceName())?;
        self.tab()?;
        self.writeString(&r.getAlignmentStart().to_string())?;
        self.tab()?;
        self.writeString(&r.getMappingQuality().to_string())?;
        self.tab()?;
        self.required(r.tryGetCigarString()?)?;
        self.tab()?;
        let mate = if r.getReferenceName() == r.getMateReferenceName()
            && r.getReferenceName() != SAMRecord::NO_ALIGNMENT_REFERENCE_NAME
        {
            "="
        } else {
            r.getMateReferenceName()
        };
        self.writeString(mate)?;
        self.tab()?;
        self.writeString(&r.getMateAlignmentStart().to_string())?;
        self.tab()?;
        self.writeString(&r.getInferredInsertSize().to_string())?;
        self.tab()?;
        if let Writer::Ascii(writer) = &mut self.writer {
            // bytesToString maps each byte to the same UTF-16 value. The
            // ASCII writer would immediately take the low byte again.
            match r.getReadBases() {
                Some([]) => writer.writeString(SAMRecord::NULL_SEQUENCE_STRING)?,
                Some(bases) => writer.write_field::<0>(bases)?,
                None => writer.writeString(&r.getReadString()?)?,
            }
            writer.writeChar(9)?;
            // Validate the entire field before writing any part of it.
            match r.getBaseQualities() {
                Some([]) => writer.writeString(SAMRecord::NULL_QUALS_STRING)?,
                Some(q) if q.iter().all(|&b| b <= 93) => writer.write_field::<33>(q)?,
                _ => self.required(r.getBaseQualityString()?.as_deref())?,
            }
        } else {
            self.writeString(&r.getReadString()?)?;
            self.tab()?;
            self.required(r.getBaseQualityString()?.as_deref())?;
        }
        let codec = TextTagCodec::new();
        if let Some(head) = r.tryGetBinaryAttributes().map_err(SAMRecordError::from)? {
            for tag in head.iter() {
                self.tab()?;
                let name = SAMTag::makeStringTag(tag.tag()).map_err(SAMRecordError::Index)?;
                if let (SAMTagValue::Character(c), Writer::Ascii(writer)) =
                    (tag.value(), &mut self.writer)
                {
                    writer.writeString(name)?;
                    writer.writeString(":A:")?;
                    writer.writeChar(i32::from(*c))?;
                    continue;
                }
                let text = if tag.isUnsignedArray() {
                    codec.encodeUnsignedArray(name, tag.value())
                } else {
                    codec.encode(name, tag.value())
                }
                .map_err(SAMRecordError::IllegalArgument)?;
                self.writeString(&text)?;
            }
        }
        Ok(())
    }
    fn line(&mut self, r: &SAMRecord) -> Result<()> {
        self.writeAlignmentNoNewline(r)?;
        Ok(self.writeString("\n")?)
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
