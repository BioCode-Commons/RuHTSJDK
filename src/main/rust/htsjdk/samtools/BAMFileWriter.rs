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
//!
//! The pool can still be compressing earlier blocks when a record is written, see
//! [`BlockCompressedOutputStream`](Bgzf). Two things are adapted to that.
//!
//! `BAMFileWriter.writeAlignment` passes the file pointers around each record to
//! `BAMIndexer.processAlignment`. Here the indexer gets marks, which count blocks. Claim: the
//! index file has the bytes that it has in HTSJDK.
//! - `BAMIndexer`, `BinningIndexBuilder`, `Bin` and `BAMIndexMetaData` only store pointers,
//!   compare them and test them for the same or an adjacent block. Marks give the same results.
//! - The indexer writes a reference when the first record of a later one arrives, and in
//!   `finish`. Before that, all earlier blocks are written and `BAMIndexer::relocate` replaces
//!   every mark with its file pointer. No mark outlives its reference.
//! - Errors of the indexer do not contain pointers. They are raised by the same record.
//!
//! With an index, the exception for a failed write names the record in which HTSJDK notices it.
//! That is the record with the first byte behind the block. `witnesses` keeps its text until
//! the block is written.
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
    collections::VecDeque,
    io::{self, Write},
    ops::{Deref, DerefMut, Range},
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

// HTSJDK formats the offending record while constructing the exception.
// A malformed lazy field can fail here too. In that case its own error
// escapes before an index exception can be constructed.
fn alignment_error(
    record: Result<String>,
    cause: impl std::error::Error + Send + Sync + 'static,
) -> SAMWriterError {
    match record {
        Ok(text) => index_error(
            format!("Exception when processing alignment for BAM index {text}"),
            cause,
        ),
        Err(error) => error,
    }
}

fn record_text(record: &SAMRecord) -> Result<String> {
    Ok(record.toString()?)
}

fn open_error(e: io::Error) -> SAMWriterError {
    if e.kind() == io::ErrorKind::InvalidInput {
        SAMRecordError::IllegalArgument(e.to_string()).into()
    } else {
        e.into()
    }
}

/// The record that contains the first bytes of these blocks.
struct Witness {
    blocks: Range<u64>,
    text: Result<String>,
}
pub struct BAMOutput<'a> {
    stream: Bgzf<'a>,
    witnesses: VecDeque<Witness>,
    /// The name for messages. HTSJDK's writer factory passes a URI here.
    filename: Option<String>,
    /// The file that names the index.
    path: Option<PathBuf>,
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
        let path = filename.as_ref().map(PathBuf::from);
        Self {
            writer: SAMFileWriterImpl::with_bam_sink(BAMOutput {
                stream,
                witnesses: VecDeque::new(),
                filename,
                path,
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
            .map(crate::htsjdk::samtools::util::IOUtil::displayPath)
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
    /// Write to `path` through `output`, as SAMFileWriterFactory does: messages
    /// name the file by its URI. HTSJDK's stream does not know the file then, so it does not look
    /// for the terminator after closing. That matters if another writer has the same file.
    pub fn withPath(
        output: impl Write + 'a,
        path: &Path,
        level: i32,
        factory: DeflaterFactory,
    ) -> Result<Self> {
        let mut writer = Self::withDeflaterFactory(output, Some(path), level, factory)?;
        let inner = writer.getWriter();
        inner.filename = Some(crate::htsjdk::samtools::util::IOUtil::displayUri(path));
        inner.stream.verifies_terminator = false;
        Ok(writer)
    }
    pub fn fromFile(path: impl AsRef<Path>) -> Result<Self> {
        Self::fromFileWithCompressionLevel(path, Bgzf::getDefaultCompressionLevel())
    }
    pub fn fromFileWithCompressionLevel(path: impl AsRef<Path>, level: i32) -> Result<Self> {
        let path = path.as_ref();
        let filename = crate::htsjdk::samtools::util::IOUtil::displayPath(path)
            .to_string_lossy()
            .into_owned();
        Ok(Self::wrap(
            Bgzf::createWithCompressionLevel(path, level).map_err(open_error)?,
            Some(filename),
        ))
    }

    /// Finish a wrapped sink (for example an MD5 sidecar) after the
    /// BGZF terminator and before the last BAI reference and counts.
    pub(crate) fn setOutputCloseAction(&mut self, close: impl FnOnce() -> io::Result<()> + 'a) {
        self.writer.getWriter().close_output = Some(Box::new(close));
    }

    /// For a private BAM sort. There is nothing to opt in to: the pool compresses the blocks of
    /// every long file, in their order.
    pub fn parallel_sorted_output(&mut self, _workers: usize) {}

    /// Write the records of private batches, whose owner clears them after each call.
    pub fn write_recycled_batches<R>(
        &mut self,
        _workers: usize,
        produce: impl FnOnce(&mut dyn FnMut(&mut SAMRecord) -> Result<()>) -> Result<R>,
    ) -> Result<R> {
        produce(&mut |row| self.writer.add_for_recycling(row))
    }

    /// Write whole batches in the same way. The caller has to stop after an error.
    pub fn write_indexed_batches<R>(
        &mut self,
        _workers: usize,
        produce: impl FnOnce(&mut dyn FnMut(&mut [SAMRecord]) -> Result<()>) -> Result<R>,
    ) -> Result<R> {
        produce(&mut |rows| {
            rows.iter_mut()
                .try_for_each(|row| self.writer.add_for_recycling(row))
        })
    }

    pub fn enableBamIndexConstruction(&mut self) -> Result<()> {
        let order=self.writer.getSortOrder().ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.SAMFileHeader$SortOrder.equals(Object)\" because the return value of \"htsjdk.samtools.BAMFileWriter.getSortOrder()\" is null".into()))?;
        if order != SortOrder::coordinate {
            return Err(sam_error(format!(
                "Not creating BAM index since not sorted by coordinates: {order}"
            )));
        }
        let path = self.writer.getWriter().path.as_ref().ok_or_else(|| {
            sam_error("Not creating BAM index since we don't have an output file name")
        })?;
        let name = path.to_string_lossy();
        let path = PathBuf::from(format!(
            "{}.bai",
            name.strip_suffix(".bam").unwrap_or(&name)
        ));
        let header = self
            .writer
            .getFileHeader()
            .ok_or_else(|| sam_error("Not creating BAM index"))?;
        if let Some(uri) = super::util::IOUtil::nonWritableFileUri(&path) {
            return Err(index_error(
                "Not creating BAM index",
                SAMException::withMessage(format!(
                    "Not creating BAM index since unable to write index file {uri}"
                )),
            ));
        }
        let index = BAMIndexer::fromFile(path, header)
            .map_err(|cause| index_error("Not creating BAM index", cause))?;
        let out = self.writer.getWriter();
        out.settle()?;
        out.stream.count_marks();
        out.index = Some(index);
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
        let start = out.stream.mark();
        if let Err(error) = out.codec.encodeBAMTo(alignment, &mut out.stream) {
            return Err(out.encoding_error(error, || Ok(alignment.getSAMString()?)));
        }
        if out.index.is_some() {
            out.index_record(alignment.decodedForEncoding()?, start, false)?;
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
    // Equivalence: EQH-INDEX-MARKS
    /// Index a record that begins at the mark `start` and ends where the stream is now.
    fn index_record(&mut self, record: &mut SAMRecord, start: i64, consumed: bool) -> Result<()> {
        self.witness(record, start);
        let mut chunk = Chunk::new(start, self.stream.mark());
        let resolve = |stream: &Bgzf<'_>, chunk: Chunk| {
            Chunk::new(
                stream.resolve(chunk.getChunkStart()),
                stream.resolve(chunk.getChunkEnd()),
            )
        };
        if self.index.as_ref().is_some_and(|i| i.completes(record)) {
            self.settle()?;
            chunk = resolve(&self.stream, chunk);
            self.relocate_index();
            self.stream.count_marks();
        }
        let Some(index) = &mut self.index else {
            return Ok(());
        };
        if !consumed {
            // The caller can look at the source of the record, which needs the file pointers.
            let span = BAMFileSpan::fromChunk(resolve(&self.stream, chunk));
            record.setFileSource(Arc::new(SAMFileSource::new(None, Some(span))));
        }
        if let Err(error) = index.process_with_chunk(record, Some(chunk)) {
            self.index = None;
            return Err(alignment_error(record_text(record), error));
        }
        Ok(())
    }

    // Equivalence: EQH-INDEX-MARKS
    fn relocate_index(&mut self) {
        if let Some(index) = &mut self.index {
            index.relocate(|mark| self.stream.resolve(mark));
        }
    }

    // Equivalence: EQH-INDEX-MARKS
    /// Keep the text of the record that ends here if it has the first byte of a block.
    fn witness(&mut self, record: &SAMRecord, start: i64) {
        let blocks = self.stream.blocks_begun(start);
        if blocks.is_empty() {
            return;
        }
        // Nobody asks for the block behind one that has been written.
        let written = self.stream.blocks_written();
        while (self.witnesses.front()).is_some_and(|w| w.blocks.end <= written + 1) {
            self.witnesses.pop_front();
        }
        if blocks.end > written + 1 {
            let text = record_text(record);
            self.witnesses.push_back(Witness { blocks, text });
        }
    }

    /// Report a failed write that HTSJDK would have reported by now.
    fn settle(&mut self) -> Result<()> {
        self.stream.settle().map_err(|error| {
            let error = super::BAMRecordError::Io(BinaryCodec::borrowed_write_error(error));
            self.write_error(error, None)
        })
    }

    /// The same for a failure to write the header, whose message names the file.
    fn settle_header(&mut self) -> Result<()> {
        let name = self.filename.as_deref();
        let result = self.stream.settle();
        result.map_err(|error| BinaryCodec::write_error(name, error).into())
    }

    // Equivalence: EQH-INDEX-MARKS
    fn write_error(
        &mut self,
        error: super::BAMRecordError,
        current: Option<Result<String>>,
    ) -> SAMWriterError {
        if self.index.take().is_none() {
            return error.into();
        }
        let next = self.stream.failed_block().map(|block| block + 1);
        let witness = std::mem::take(&mut self.witnesses)
            .into_iter()
            .find(|w| next.is_some_and(|block| w.blocks.contains(&block)))
            .map(|w| w.text);
        match witness.or(current) {
            Some(text) => alignment_error(text, error),
            None => error.into(),
        }
    }

    /// The error for a record that could not be written. An earlier failure to write a block
    /// comes first.
    fn encoding_error(
        &mut self,
        error: super::BAMRecordError,
        text: impl FnOnce() -> Result<String>,
    ) -> SAMWriterError {
        if let Err(earlier) = self.settle() {
            return earlier;
        }
        let text = self.index.is_some().then(text);
        self.write_error(error, text)
    }

    fn write_record(&mut self, record: &mut SAMRecord, consumed: bool) -> Result<()> {
        let start = if self.index.is_some() {
            self.stream.mark()
        } else {
            0
        };
        let encoded = self
            .codec
            .encode_borrowed(record, &mut self.stream.record_writer());
        if let Err(error) = encoded {
            return Err(self.encoding_error(error, || record_text(record)));
        }
        if self.index.is_some() {
            self.index_record(record, start, consumed)?;
        }
        Ok(())
    }
}
impl SAMWriterSink for BAMOutput<'_> {
    fn settle(&mut self) -> Result<()> {
        BAMOutput::settle(self)
    }
    fn writeAlignment(&mut self, record: &mut SAMRecord) -> Result<()> {
        self.write_record(record, false)
    }
    fn write_consumed(&mut self, record: &mut SAMRecord) -> Result<()> {
        self.write_record(record, true)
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
        BAMFileWriter::writeBinaryHeaderWithText(&mut output, header, &header.getSAMString())?;
        // A header can be long. Its errors name the file.
        drop(output);
        self.settle_header()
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
        drop(output);
        self.settle_header()
    }
    fn finish(&mut self) -> Result<()> {
        // Release the index even on failure. A later finish must never
        // complete it after a failed primary or digest close.
        let settled = BAMOutput::settle(self);
        let index = self.index.take();
        let close_output = self.close_output.take();
        settled?;
        self.stream.close().map_err(BinaryCodec::close_error)?;
        if let Some(close) = close_output {
            close()?;
        }
        if let Some(mut index) = index {
            index.relocate(|mark| self.stream.resolve(mark));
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
    fn settle(&mut self) -> Result<()> {
        SAMFileWriter::settle(&mut self.writer)
    }
    fn close(&mut self) -> Result<()> {
        self.writer.close()
    }
}
