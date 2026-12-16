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

//! BGZF-compressed BAM output, with optional coordinate index creation.
//! A complete file ends with an empty BGZF block. The standalone header
//! operation flushes only its data blocks so another stream can follow.
#![allow(non_snake_case)]

use super::{
    util::{
        zip::DeflaterFactory, BinaryCodec, BlockCompressedOutputStream as Bgzf,
        ProgressLoggerInterface,
    },
    BAMFileConstants, BAMFileSpan, BAMIndexer, BAMRecord, BAMRecordCodec, Chunk, SAMAttributeError,
    SAMException, SAMFileHeader, SAMFileSource, SAMFileWriter, SAMFileWriterImpl, SAMRecord,
    SAMRecordError, SAMTextHeaderCodec, SAMWriterError, SAMWriterSink, SortOrder,
};
use std::{
    io::{self, Write},
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::Arc,
};

type Result<T> = std::result::Result<T, SAMWriterError>;

fn sam_error(message: impl Into<String>) -> SAMWriterError {
    SAMRecordError::from(SAMAttributeError::Sam(message.into())).into()
}

// Keep the public writer error variants exhaustive for existing callers.
fn index_error(
    message: impl Into<String>,
    cause: impl std::error::Error + Send + Sync + 'static,
) -> SAMWriterError {
    SAMWriterError::Io(io::Error::other(SAMException::withMessageAndCause(
        message, cause,
    )))
}

fn open_error(e: io::Error) -> SAMWriterError {
    if e.kind() == io::ErrorKind::InvalidInput {
        SAMRecordError::IllegalArgument(e.to_string()).into()
    } else {
        e.into()
    }
}

pub struct BAMOutput<'a> {
    stream: Bgzf<'a>,
    filename: Option<String>,
    codec: BAMRecordCodec<'static>,
    dictionary: Option<Vec<(String, i32)>>,
    index: Option<BAMIndexer<'static>>,
    close_output: Option<Box<dyn FnOnce() -> io::Result<()> + 'a>>,
}

/// SAMFileWriterImpl handles SAM records, sort checking and disk-backed sorts.
/// Direct writes of BAM records use the original variable bytes when possible.
pub struct BAMFileWriter<'a> {
    writer: SAMFileWriterImpl<BAMOutput<'a>>,
}

impl<'a> Deref for BAMFileWriter<'a> {
    type Target = SAMFileWriterImpl<BAMOutput<'a>>;
    fn deref(&self) -> &Self::Target {
        &self.writer
    }
}
impl DerefMut for BAMFileWriter<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.writer
    }
}

impl<'a> BAMFileWriter<'a> {
    fn wrap(stream: Bgzf<'a>, filename: Option<String>) -> Self {
        Self {
            writer: SAMFileWriterImpl::withSink(BAMOutput {
                stream,
                filename,
                codec: BAMRecordCodec::new(None),
                dictionary: None,
                index: None,
                close_output: None,
            }),
        }
    }
    pub fn new(output: impl Write + 'a, file: Option<&Path>) -> Result<Self> {
        Self::withCompressionLevel(output, file, Bgzf::getDefaultCompressionLevel())
    }
    pub fn withCompressionLevel(
        output: impl Write + 'a,
        file: Option<&Path>,
        level: i32,
    ) -> Result<Self> {
        Self::withDeflaterFactory(output, file, level, Bgzf::getDefaultDeflaterFactory())
    }
    pub fn withDeflaterFactory(
        output: impl Write + 'a,
        file: Option<&Path>,
        level: i32,
        factory: DeflaterFactory,
    ) -> Result<Self> {
        let filename = file
            .map(std::path::absolute)
            .transpose()?
            .map(|s| s.to_string_lossy().into_owned());
        Ok(Self::wrap(
            Bgzf::withDeflaterFactory(output, file, level, factory).map_err(open_error)?,
            filename,
        ))
    }
    pub fn withFilename(
        output: impl Write + 'a,
        filename: Option<&str>,
        level: i32,
        factory: DeflaterFactory,
    ) -> Result<Self> {
        Ok(Self::wrap(
            Bgzf::withDeflaterFactory(output, None, level, factory).map_err(open_error)?,
            filename.map(str::to_owned),
        ))
    }
    pub fn fromFile(path: impl AsRef<Path>) -> Result<Self> {
        Self::fromFileWithCompressionLevel(path, Bgzf::getDefaultCompressionLevel())
    }
    pub fn fromFileWithCompressionLevel(path: impl AsRef<Path>, level: i32) -> Result<Self> {
        let path = path.as_ref();
        let filename = std::path::absolute(path)?.to_string_lossy().into_owned();
        Ok(Self::wrap(
            Bgzf::createWithCompressionLevel(path, level).map_err(open_error)?,
            Some(filename),
        ))
    }

    /// Finish a wrapped sink (for example an MD5 sidecar) after the
    /// BGZF terminator and before the last BAI reference and counts.
    pub fn setOutputCloseAction(&mut self, close: impl FnOnce() -> io::Result<()> + 'a) {
        self.writer.getWriter().close_output = Some(Box::new(close));
    }

    pub fn enableBamIndexConstruction(&mut self) -> Result<()> {
        let order=self.writer.getSortOrder().ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.SAMFileHeader$SortOrder.equals(Object)\" because the return value of \"htsjdk.samtools.BAMFileWriter.getSortOrder()\" is null".into()))?;
        if order != SortOrder::coordinate {
            return Err(sam_error(format!(
                "Not creating BAM index since not sorted by coordinates: {order}"
            )));
        }
        let name = self.writer.getFilename().ok_or_else(|| {
            sam_error("Not creating BAM index since we don't have an output file name")
        })?;
        let path = PathBuf::from(format!("{}.bai", name.strip_suffix(".bam").unwrap_or(name)));
        let header = self
            .writer
            .getFileHeader()
            .ok_or_else(|| sam_error("Not creating BAM index"))?;
        let index = BAMIndexer::fromFile(path, header)
            .map_err(|cause| index_error("Not creating BAM index", cause))?;
        self.writer.getWriter().index = Some(index);
        Ok(())
    }

    /// Rebind the reference indices before output. A sorted collection retains
    /// owned SAM records and may normalize tag encodings in a temporary run.
    pub fn addBAMAlignment(&mut self, mut alignment: BAMRecord) -> Result<()> {
        if self.writer.getSortOrder() != Some(SortOrder::unsorted) {
            return self.writer.addBAMAlignment(alignment);
        }
        let header = self.writer.getSharedHeader();
        if let Some(h) = header.as_deref() {
            SAMRecord::resolveIndexFromName(alignment.getReferenceName(), Some(h), true)?;
            SAMRecord::resolveIndexFromName(alignment.getMateReferenceName(), Some(h), true)?;
        }
        alignment.setHeader(header)?;
        self.writeBAMAlignment(&mut alignment)
    }
    pub fn writeBAMAlignment(&mut self, alignment: &mut BAMRecord) -> Result<()> {
        let out = self.writer.getWriter();
        let start = out.stream.getFilePointer();
        if let Err(error) = out.codec.encodeBAMTo(alignment, &mut out.stream) {
            if out.index.take().is_some() {
                return Err(index_error(
                    format!(
                        "Exception when processing alignment for BAM index {}",
                        alignment.getSAMString().unwrap_or_default()
                    ),
                    error,
                ));
            }
            return Err(error.into());
        }
        if out.index.is_some() {
            out.indexAlignment(alignment.decodedForEncoding()?, start)?;
        }
        Ok(())
    }
    /// Write only a BGZF-compressed BAM header, retaining the supplied version.
    pub fn writeHeader(output: impl Write, header: &SAMFileHeader) -> Result<()> {
        let mut stream = Bgzf::new(output, None)?;
        Self::writeBinaryHeader(&mut BinaryCodec::fromOutputStream(&mut stream), header)?;
        stream.flush()?;
        Ok(())
    }
    pub fn writeBinaryHeader(output: &mut BinaryCodec<'_>, header: &SAMFileHeader) -> Result<()> {
        Self::writeBinaryHeaderWithText(output, header, &SAMTextHeaderCodec::render(header, true))
    }
    pub fn writeBinaryHeaderWithText(
        output: &mut BinaryCodec<'_>,
        header: &SAMFileHeader,
        text: &str,
    ) -> Result<()> {
        let dictionary = header.getSequenceDictionary();
        output.writeBytes(&BAMFileConstants::BAM_MAGIC)?;
        output.writeString(text, true, false)?;
        output.writeInt(dictionary.size())?;
        for sequence in dictionary.getSequences() {
            let name = sequence
                .getSequenceName()
                .ok_or_else(|| SAMRecordError::NullPointer("Sequence name is null".into()))?;
            output.writeString(name, true, true)?;
            output.writeInt(sequence.getSequenceLength())?;
        }
        Ok(())
    }
}

impl BAMOutput<'_> {
    pub fn getFilePointer(&self) -> i64 {
        self.stream.getFilePointer()
    }
    fn indexAlignment(&mut self, record: &mut SAMRecord, start: i64) -> Result<()> {
        if let Some(index) = &mut self.index {
            let end = self.stream.getFilePointer();
            let span = BAMFileSpan::fromChunk(Chunk::new(start, end));
            record.setFileSource(Arc::new(SAMFileSource::new(None, Some(span))));
            if let Err(error) = index.processAlignment(record) {
                self.index = None;
                return Err(index_error(
                    format!(
                        "Exception when processing alignment for BAM index {}",
                        record.toString().unwrap_or_default()
                    ),
                    error,
                ));
            }
        }
        Ok(())
    }
}
impl SAMWriterSink for BAMOutput<'_> {
    fn writeAlignment(&mut self, record: &mut SAMRecord) -> Result<()> {
        let start = self.stream.getFilePointer();
        if let Err(error) = self.codec.encodeTo(record, &mut self.stream) {
            if self.index.take().is_some() {
                return Err(index_error(
                    format!(
                        "Exception when processing alignment for BAM index {}",
                        record.toString().unwrap_or_default()
                    ),
                    error,
                ));
            }
            return Err(error.into());
        }
        self.indexAlignment(record, start)
    }
    fn writeHeaderRecord(&mut self, header: &SAMFileHeader) -> Result<()> {
        self.dictionary = Some(
            header
                .getSequenceDictionary()
                .getSequences()
                .iter()
                .map(|s| {
                    (
                        s.getSequenceName().unwrap_or_default().to_owned(),
                        s.getSequenceLength(),
                    )
                })
                .collect(),
        );
        let mut output = BinaryCodec::fromOutputStream(&mut self.stream);
        output.setOutputFileName(self.filename.as_deref());
        BAMFileWriter::writeBinaryHeaderWithText(&mut output, header, &header.getSAMString())
    }
    fn writeHeader(&mut self, text: &str) -> Result<()> {
        let mut output = BinaryCodec::fromOutputStream(&mut self.stream);
        output.setOutputFileName(self.filename.as_deref());
        output.writeBytes(&BAMFileConstants::BAM_MAGIC)?;
        output.writeString(text, true, false)?;
        let dictionary=self.dictionary.as_deref().ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.SAMFileHeader.getSequenceDictionary()\" because \"samFileHeader\" is null".into()))?;
        output.writeInt(dictionary.len() as i32)?;
        for (name, length) in dictionary {
            output.writeString(name, true, true)?;
            output.writeInt(*length)?;
        }
        Ok(())
    }
    fn finish(&mut self) -> Result<()> {
        // Release the index even on failure. A later finish must never
        // complete it after a failed primary or digest close.
        let index = self.index.take();
        self.stream.close()?;
        if let Some(close) = self.close_output.take() {
            close()?;
        }
        if let Some(mut index) = index {
            index
                .finish()
                .map_err(|cause| index_error("Exception writing BAM index file", cause))?;
        }
        Ok(())
    }
    fn getFilename(&self) -> Option<&str> {
        self.filename.as_deref()
    }
}

impl SAMFileWriter for BAMFileWriter<'_> {
    fn addAlignment(&mut self, record: SAMRecord) -> Result<()> {
        self.writer.addAlignment(record)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.writer.getFileHeader()
    }
    fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        self.writer.setProgressLogger(progress);
    }
    fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        self.writer.setSortOrderChecking(check)
    }
    fn close(&mut self) -> Result<()> {
        self.writer.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    struct FailIndexFlush;
    impl Write for FailIndexFlush {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "index pipe closed",
            ))
        }
    }

    fn indexed() -> BAMFileWriter<'static> {
        let mut header = SAMFileHeader::new();
        header.setSortOrder(SortOrder::coordinate);
        let mut writer = BAMFileWriter::new(io::sink(), None).unwrap();
        writer.getWriter().index = Some(BAMIndexer::new(FailIndexFlush, &header).unwrap());
        writer
    }

    #[test]
    fn failed_index_finish_preserves_the_io_cause() {
        let error = indexed().close().unwrap_err();
        assert!(matches!(error, SAMWriterError::Io(_)));
        assert_eq!(error.className(), "htsjdk.samtools.SAMException");
        assert_eq!(error.to_string(), "Exception writing BAM index file");
        let mut cause: &dyn Error = &error;
        while let Some(next) = cause.source() {
            cause = next;
        }
        assert_eq!(cause.to_string(), "index pipe closed");
    }

    #[test]
    fn failed_close_action_abandons_index_even_on_repeated_finish() {
        let mut writer = indexed();
        writer.setOutputCloseAction(|| Err(io::Error::other("digest failed")));
        assert!(writer
            .close()
            .unwrap_err()
            .to_string()
            .contains("digest failed"));
        writer.close().unwrap();
        writer.finish().unwrap();
    }
}
