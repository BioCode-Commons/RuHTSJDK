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
    bam_record_codec::CheckedSpan,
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
    path::Path,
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
    record: &SAMRecord,
    cause: impl std::error::Error + Send + Sync + 'static,
) -> SAMWriterError {
    match record.toString() {
        Ok(text) => index_error(
            format!("Exception when processing alignment for BAM index {text}"),
            cause,
        ),
        Err(error) => error.into(),
    }
}

fn open_error(e: io::Error) -> SAMWriterError {
    if e.kind() == io::ErrorKind::InvalidInput {
        SAMRecordError::IllegalArgument(e.to_string()).into()
    } else {
        e.into()
    }
}

// Keep complete records until their index updates have succeeded. At
// most one window of previews is live. The output still advances record
// by record, including on a reference switch or a failed index update.
struct IndexWindow {
    // A private presorted writer owns the uncommitted BGZF tail from
    // its first staged row through index replay. Ordinary sort drains keep
    // their original stream and error behavior.
    direct: bool,
    origin: Option<i64>,
    bytes: Vec<u8>,
    rows: Vec<(SAMRecord, usize)>,
    limit: usize,
}
pub struct BAMOutput<'a> {
    stream: Bgzf<'a>,
    sort_workers: usize,
    window: Option<Box<IndexWindow>>,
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
            writer: SAMFileWriterImpl::with_bam_sink(BAMOutput {
                stream,
                sort_workers: 0,
                window: None,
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
        let filename = file.map(Self::getPathString).transpose()?;
        Ok(Self::wrap(
            Bgzf::withDeflaterFactory(output, file, level, factory).map_err(open_error)?,
            filename,
        ))
    }
    // File.getAbsolutePath preserves dot components. Resolving or
    // canonicalizing them changes the file name reported by this writer.
    fn getPathString(path: &Path) -> io::Result<String> {
        let path = if path.is_absolute() {
            path.to_owned()
        } else {
            let mut absolute = std::env::current_dir()?;
            if !path.as_os_str().is_empty() {
                absolute.push(path);
            }
            absolute
        };
        let name = path.to_string_lossy();
        #[cfg(unix)]
        if name.contains("//") || (name.len() > 1 && name.ends_with('/')) {
            let mut normalized = String::new();
            for part in name.split('/').filter(|part| !part.is_empty()) {
                normalized.push('/');
                normalized.push_str(part);
            }
            if normalized.is_empty() {
                normalized.push('/');
            }
            return Ok(normalized);
        }
        Ok(name.into_owned())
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
        let filename = Self::getPathString(path)?;
        Ok(Self::wrap(
            Bgzf::createWithCompressionLevel(path, level).map_err(open_error)?,
            Some(filename),
        ))
    }

    /// Factory file targets report the URI used by the HTSJDK Path overload.
    /// Install the encoded URI before resolving a sidecar index.
    pub(super) fn setOutputResource(&mut self, uri: String) {
        self.writer.getWriter().filename = Some(uri);
    }

    /// Finish a wrapped sink (for example an MD5 sidecar) after the
    /// BGZF terminator and before the last BAI reference and counts.
    pub(crate) fn setOutputCloseAction(&mut self, close: impl FnOnce() -> io::Result<()> + 'a) {
        self.writer.getWriter().close_output = Some(Box::new(close));
    }

    /// Opt in to ordered compression for a private BAM sort. Indexed
    /// drains preview compressed bytes but retain synchronous commits.
    pub fn parallel_sorted_output(&mut self, workers: usize) {
        if matches!(
            self.writer.getSortOrder(),
            Some(SortOrder::queryname | SortOrder::coordinate)
        ) {
            self.writer.getWriter().sort_workers = workers.min(31);
        }
    }
    // The factory can opt in only for a private, synchronous BAM writer.
    pub(super) fn parallel_indexed_output(&mut self, workers: usize) {
        if !self.writer.presorted_coordinate() {
            return;
        }
        let output = self.writer.getWriter();
        if output.index.is_some() && output.stream.start_preview(workers) {
            output.window = Some(Box::new(IndexWindow {
                direct: true,
                origin: None,
                bytes: Vec::new(),
                rows: Vec::new(),
                limit: output
                    .stream
                    .preview_limit()
                    .min(workers * 2)
                    .saturating_mul(65536),
            }));
        }
    }
    /// Drain private batches on one writer. Restrict the callback to record
    /// submission, since a BGZF file pointer is only final after the ordered
    /// compression queue has drained. BAI writers stay synchronous.
    pub fn write_recycled_batches<R>(
        &mut self,
        workers: usize,
        produce: impl FnOnce(&mut dyn FnMut(&mut SAMRecord) -> Result<()>) -> Result<R>,
    ) -> Result<R> {
        let parallel = workers >= 2 && self.writer.getWriter().index.is_none();
        if parallel {
            self.writer.getWriter().stream.begin_sorted_members(workers);
        }
        let body = produce(&mut |row| self.writer.add_for_recycling(row));
        if parallel {
            self.writer.getWriter().finish_members()?;
        }
        body
    }
    /// Encode private presorted batches once, with concurrent compression
    /// and in-order index updates. Stop submitting after the first error.
    pub fn write_indexed_batches<R>(
        &mut self,
        workers: usize,
        produce: impl FnOnce(&mut dyn FnMut(&mut [SAMRecord]) -> Result<()>) -> Result<R>,
    ) -> Result<R> {
        use super::util::BlockCompressedStreamConstants as C;
        const BLOCK: usize = C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE;
        let width = workers.min(31);
        if !self.writer.presorted_coordinate()
            || self.writer.getWriter().index.is_none()
            || !self.writer.getWriter().stream.start_preview(width)
        {
            return produce(&mut |rows| {
                for row in rows {
                    self.writer.add_for_recycling(row)?;
                }
                Ok(())
            });
        }
        // Queue up to two BGZF blocks per available core. Keep release
        // ordered so the BAI always sees committed virtual offsets.
        let limit = self.writer.getWriter().stream.preview_limit();
        let window = limit.saturating_mul(BLOCK);
        // With four available CPUs, stage up to one extra window of bytes
        // from the same input batch. Only committed blocks release slots.
        let refill = limit == 8 && !cfg!(feature = "scoped-bgzf");
        let stage_limit = if refill { window * 2 } else { window };
        let record_limit = limit.saturating_mul(256).clamp(4096, 65536);
        let mut ends = Vec::new();
        let result = produce(&mut |rows| {
            let mut first = 0;
            while first < rows.len() {
                let sink = self.writer.getWriter();
                let mut start = sink.stream.getFilePointer();
                let Some(mut bytes) = sink.stream.take_index_tail() else {
                    for row in &mut rows[first..] {
                        self.writer.add_for_recycling(row)?;
                    }
                    return Ok(());
                };
                ends.clear();
                let mut failure = None;
                let mut slow = false;
                let mut sent = 0;
                for row in &mut rows[first..] {
                    if let Err(e) = self.writer.prepare_alignment(row) {
                        failure = Some((e, false));
                        break;
                    }
                    let sink = self.writer.getWriter();
                    // Reuse only the span checked while writing this frame.
                    // Drain the request even on failure or the long-CIGAR path.
                    sink.codec.capture_span = Some(None);
                    let staged = sink.codec.stage_sorted_record(row, &mut bytes);
                    let span = sink.codec.capture_span.take().flatten();
                    match staged {
                        Ok(true) => {}
                        Ok(false) => {
                            slow = true;
                            break;
                        }
                        Err(e) => {
                            failure = Some((alignment_error(row, e), true));
                            break;
                        }
                    }
                    ends.push((bytes.len(), span));
                    while bytes.len() - sent >= BLOCK && sent < window {
                        if !sink.stream.queue_index_block(&bytes[sent..sent + BLOCK]) {
                            break;
                        }
                        sent += BLOCK;
                    }
                    if bytes.len() >= stage_limit || ends.len() == record_limit {
                        break;
                    }
                }
                let sink = self.writer.getWriter();
                let staged = ends.last().map_or(0, |e| e.0);
                let mut consumed = 0;
                for (end, span) in &mut ends {
                    let end = *end;
                    let row = &mut rows[first];
                    let previous = consumed;
                    let pos = sink.advance_index(row, &bytes, &mut consumed, end)?;
                    if let Err(e) = sink.index_at(row, start, pos, true, span.take()) {
                        sink.stream.return_index_tail(bytes, consumed, end);
                        return Err(e);
                    }
                    start = pos;
                    first += 1;
                    if refill && consumed != previous {
                        // Oversized records may have used the serial fallback.
                        // Never requeue a block whose address was committed.
                        sent = sent.max(consumed);
                        while staged.saturating_sub(sent) >= BLOCK && sent - consumed < window {
                            if !sink.stream.queue_index_block(&bytes[sent..sent + BLOCK]) {
                                break;
                            }
                            sent += BLOCK;
                        }
                    }
                }
                let end = bytes.len();
                if failure.as_ref().is_some_and(|x| x.1)
                    && end > ends.last().map_or((start & 65535) as usize, |e| e.0)
                {
                    sink.advance_index(&rows[first], &bytes, &mut consumed, end)?;
                }
                sink.stream.return_index_tail(bytes, consumed, end);
                if let Some((e, encoded)) = failure {
                    if encoded {
                        sink.index = None;
                    }
                    return Err(e);
                }
                if slow {
                    sink.write_record(&mut rows[first], true)?;
                    first += 1;
                }
            }
            Ok(())
        });
        self.writer.getWriter().stream.stop_preview();
        result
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
        let index = self.createBamIndex(name)?;
        self.writer.getWriter().index = Some(index);
        Ok(())
    }

    fn createBamIndex(&self, name: &str) -> Result<BAMIndexer<'static>> {
        let base = name.strip_suffix(".bam").unwrap_or(name);
        let path = super::util::IOUtil::getPath(&format!("{base}.bai"))
            .map_err(|cause| index_error("Not creating BAM index", cause))?;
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
        BAMIndexer::fromFile(path, header)
            .map_err(|cause| index_error("Not creating BAM index", cause))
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
    // BamConverter owns the record and never exposes its output file source.
    // Pass the exact virtual offsets directly to the indexer. A failure still
    // materializes the complete record for the standard Java diagnostic.
    pub(super) fn write_converted_bam(&mut self, mut row: BAMRecord) -> Result<()> {
        let out = self.writer.getWriter();
        let start = out.index.as_ref().map(|_| out.stream.getFilePointer());
        if let Err(error) = out
            .codec
            .encode_bam_borrowed(&mut row, &mut out.stream.record_writer())
        {
            if out.index.take().is_some() {
                return Err(index_error(
                    format!(
                        "Exception when processing alignment for BAM index {}",
                        row.getSAMString()?
                    ),
                    error,
                ));
            }
            return Err(error.into());
        }
        if let (Some(index), Some(start)) = (&mut out.index, start) {
            let chunk = Chunk::new(start, out.stream.getFilePointer());
            let fields = row.index_fields_for_copy()?;
            if let Err(error) = index.process_with_chunk(fields, Some(chunk), None) {
                out.index = None;
                return Err(index_error(
                    format!(
                        "Exception when processing alignment for BAM index {}",
                        row.getSAMString()?
                    ),
                    error,
                ));
            }
        }
        Ok(())
    }

    pub fn writeBAMAlignment(&mut self, alignment: &mut BAMRecord) -> Result<()> {
        let out = self.writer.getWriter();
        let start = out.stream.getFilePointer();
        if let Err(error) = out.codec.encodeBAMTo(alignment, &mut out.stream) {
            if out.index.take().is_some() {
                return Err(index_error(
                    format!(
                        "Exception when processing alignment for BAM index {}",
                        alignment.getSAMString()?
                    ),
                    error,
                ));
            }
            return Err(error.into());
        }
        if out.index.is_some() {
            out.indexAlignment(alignment.decodedForEncoding()?, start, false)?;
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
    fn indexAlignment(&mut self, record: &mut SAMRecord, start: i64, consumed: bool) -> Result<()> {
        self.index_at(record, start, self.stream.getFilePointer(), consumed, None)
    }
    fn index_at(
        &mut self,
        record: &mut SAMRecord,
        start: i64,
        end: i64,
        consumed: bool,
        span: Option<CheckedSpan>,
    ) -> Result<()> {
        if let Some(index) = &mut self.index {
            let chunk = Chunk::new(start, end);
            let result = if consumed {
                index.process_with_chunk(record, Some(chunk), span)
            } else {
                let span = BAMFileSpan::fromChunk(chunk);
                record.setFileSource(Arc::new(SAMFileSource::new(None, Some(span))));
                index.processAlignment(record)
            };
            if let Err(error) = result {
                self.index = None;
                return Err(alignment_error(record, error));
            }
        }
        Ok(())
    }
    fn advance_index(
        &mut self,
        row: &SAMRecord,
        bytes: &[u8],
        consumed: &mut usize,
        end: usize,
    ) -> Result<i64> {
        self.stream
            .index_position(bytes, consumed, end)
            .map_err(|e| {
                self.index = None;
                alignment_error(
                    row,
                    super::BAMRecordError::Io(BinaryCodec::borrowed_write_error(e)),
                )
            })
    }
    fn finish_members(&mut self) -> Result<()> {
        // A write failure from an earlier member precedes later input errors.
        self.stream.end_sorted_members().map_err(|error| {
            SAMWriterError::Binary(super::BAMRecordError::Io(
                BinaryCodec::borrowed_write_error(error),
            ))
        })
    }
    fn flush_window(&mut self) -> Result<()> {
        let Some(mut window) = self.window.take() else {
            return Ok(());
        };
        self.stream.preview_blocks(&window.bytes);
        if let Some(mut start) = window.origin.take() {
            // The submitted prefix is immutable. Commit it in order and
            // derive the BAI positions directly from the compressed lengths.
            let mut consumed = 0;
            for (row, end) in &mut window.rows {
                let pos = self.advance_index(row, &window.bytes, &mut consumed, *end)?;
                if let Err(e) = self.index_at(row, start, pos, true, None) {
                    self.stream.return_index_tail(window.bytes, consumed, *end);
                    return Err(e);
                }
                start = pos;
            }
            let end = window.bytes.len();
            self.stream
                .return_index_tail(std::mem::take(&mut window.bytes), consumed, end);
            window.rows.clear();
            self.window = Some(window);
            return Ok(());
        }
        let mut begin = 0;
        for (row, end) in &mut window.rows {
            let start = self.stream.getFilePointer();
            if let Err(error) = self
                .stream
                .record_writer()
                .write_all(&window.bytes[begin..*end])
            {
                self.index = None;
                return Err(alignment_error(
                    row,
                    super::BAMRecordError::Io(BinaryCodec::borrowed_write_error(error)),
                ));
            }
            self.indexAlignment(row, start, true)?;
            begin = *end;
        }
        window.bytes.clear();
        window.rows.clear();
        self.window = Some(window);
        Ok(())
    }

    fn write_record(&mut self, record: &mut SAMRecord, consumed: bool) -> Result<()> {
        let start = if self.index.is_some() {
            self.stream.getFilePointer()
        } else {
            0
        };
        let encoded =
            self.codec
                .encode_borrowed(record, &mut self.stream.record_writer(), consumed);
        let span = match encoded {
            Ok(span) => span,
            Err(error) => {
                if self.index.take().is_some() {
                    return Err(alignment_error(record, error));
                }
                return Err(error.into());
            }
        };
        if self.index.is_none() {
            return Ok(());
        }
        self.index_at(record, start, self.stream.getFilePointer(), consumed, span)
    }
}
impl SAMWriterSink for BAMOutput<'_> {
    fn drain_records(&mut self, write: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        if self.sort_workers < 2 {
            return write(self);
        }
        if self.index.is_some() {
            if !self.stream.start_preview(self.sort_workers) {
                return write(self);
            }
            self.window = Some(Box::new(IndexWindow {
                direct: false,
                origin: None,
                bytes: Vec::new(),
                rows: Vec::new(),
                limit: self.stream.preview_limit().saturating_mul(65536),
            }));
            let result = write(self);
            let pending = self.flush_window();
            self.window = None;
            self.stream.stop_preview();
            pending?;
            return result;
        }
        self.stream.begin_sorted_members(self.sort_workers);
        let result = write(self);
        self.finish_members()?;
        result
    }
    fn writeAlignment(&mut self, record: &mut SAMRecord) -> Result<()> {
        self.write_record(record, false)
    }
    fn write_consumed(&mut self, record: &mut SAMRecord) -> Result<()> {
        self.write_record(record, true)
    }
    fn write_sorted_record(&mut self, mut record: SAMRecord) -> Result<()> {
        let Some(window) = &mut self.window else {
            return self.write_record(&mut record, true);
        };
        if window.direct && window.origin.is_none() {
            let start = self.stream.getFilePointer();
            let Some(tail) = self.stream.take_index_tail() else {
                return self.write_record(&mut record, true);
            };
            window.bytes = tail;
            window.origin = Some(start);
        }
        let previous = window.bytes.len();
        match self.codec.stage_sorted_record(&record, &mut window.bytes) {
            Ok(true) => {}
            Ok(false) => {
                self.flush_window()?;
                return self.write_record(&mut record, true);
            }
            Err(error) => {
                // A failed encoding may already have produced part of this
                // record. Commit earlier records and that prefix exactly once.
                // A write failure in the prefix precedes the encoding error.
                let prefix = window.bytes.split_off(previous);
                self.flush_window()?;
                let cause = if prefix.is_empty() {
                    error
                } else {
                    match self.stream.record_writer().write_all(&prefix) {
                        Ok(()) => error,
                        Err(io) => super::BAMRecordError::Io(BinaryCodec::borrowed_write_error(io)),
                    }
                };
                self.index = None;
                return Err(alignment_error(&record, cause));
            }
        }
        // Start compression while subsequent records are still arriving
        // from the sort merge. Only flush_window can advance the BAI.
        const BLOCK: usize =
            super::util::BlockCompressedStreamConstants::DEFAULT_UNCOMPRESSED_BLOCK_SIZE;
        if window.bytes.len() / BLOCK > previous / BLOCK {
            self.stream.preview_blocks(&window.bytes);
        }
        window.rows.push((record, window.bytes.len()));
        if window.rows.len() >= (window.limit / 256).clamp(4096, 65536)
            || window.bytes.len() >= window.limit
        {
            self.flush_window()?;
        }
        Ok(())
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
        if self.window.is_some() {
            self.flush_window()?;
            self.window = None;
            self.stream.stop_preview();
        }
        // Release the index even on failure. A later finish must never
        // complete it after a failed primary or digest close.
        let index = self.index.take();
        let close_output = self.close_output.take();
        self.stream.close()?;
        if let Some(close) = close_output {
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
    fn addAlignment(&mut self, mut record: SAMRecord) -> Result<()> {
        if self.writer.getWriter().window.is_none() {
            return self.writer.addAlignment(record);
        }
        match self.writer.prepare_alignment(&mut record) {
            Ok(true) => self.writer.getWriter().write_sorted_record(record),
            Ok(false) => unreachable!("indexed preview requires presorted coordinates"),
            Err(error) => {
                self.writer.getWriter().flush_window()?;
                Err(error)
            }
        }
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
