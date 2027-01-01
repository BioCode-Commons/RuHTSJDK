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

//! Common SAM and BAM reading interfaces. The adapter exposes owned SAM
//! records with deferred binary attributes and typed read errors.
//! Use BAMFileReader directly for access to the original BAM variable block.
#![allow(non_snake_case, non_camel_case_types)]

use super::{
    util::{htsget::HtsgetRequestError, CloseableIterator, IteratorError, SAMRecordPrefetchError},
    BAMFileIterator, BAMFileReader, BAMFileReaderError, BAMFileSpan, BAMIndex, BAMIndexError,
    BAMReaderIndex, BAMReaderType, QueryInterval, SAMFileHeader, SAMHeaderError, SAMLineError,
    SAMRecord, SAMRecordError, SAMRecordFactory, SAMSortOrderChecker, SAMTextReader, SortOrder,
    ValidationStringency,
};
use std::{any::Any, fmt, io, sync::Arc};

type Result<T> = std::result::Result<T, SamReaderError>;
type Factory = Arc<dyn SAMRecordFactory + Send + Sync>;
type Source = Arc<dyn Any + Send + Sync>;

#[derive(Debug)]
pub enum SamReaderError {
    Bam(BAMFileReaderError),
    Htsget(HtsgetRequestError),
    Prefetch(SAMRecordPrefetchError),
    Index(BAMIndexError),
    Indexing(super::SAMException),
    Io(io::Error),
    Record(SAMRecordError),
    Header(SAMHeaderError),
    Line(SAMLineError),
    Unsupported(Option<&'static str>),
    Validation(String, Box<Self>),
    Bounds(String),
}
impl SamReaderError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Bam(e) => e.className(),
            Self::Htsget(e) => e.className(),
            Self::Prefetch(e) => e.className(),
            Self::Index(e) => e.className(),
            Self::Indexing(e) => e.getClassName(),
            // Format detection inflates the first BGZF member before a
            // BinaryCodec exists. Preserve unchecked decoder failures here too.
            Self::Io(e)
                if super::cram::structure::block::Block::is_crc_mismatch(e)
                    || super::util::BlockGunzipper::intel_error_message(e).is_some() =>
            {
                "java.lang.RuntimeException"
            }
            Self::Io(_) => "htsjdk.samtools.util.RuntimeIOException",
            Self::Record(e) => e.className(),
            Self::Header(e) => e.className(),
            Self::Line(e) => e.className(),
            Self::Unsupported(_) => "java.lang.UnsupportedOperationException",
            Self::Validation(..) => "htsjdk.samtools.SAMException",
            Self::Bounds(_) => "java.lang.IndexOutOfBoundsException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Bam(e) => e.getMessage(),
            Self::Htsget(e) => e.getMessage(),
            Self::Index(e) => e.getMessage(),
            Self::Indexing(e) => e.getMessage().map(str::to_owned),
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Unsupported(s) => s.map(str::to_owned),
            _ => Some(self.to_string()),
        }
    }
    pub(super) fn illegal_state(message: impl Into<String>) -> Self {
        Self::Record(SAMRecordError::IllegalState(message.into()))
    }
    pub(super) fn illegal_argument(message: impl Into<String>) -> Self {
        Self::Record(SAMRecordError::IllegalArgument(message.into()))
    }
}
impl fmt::Display for SamReaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bam(e) => fmt::Display::fmt(e, f),
            Self::Htsget(e) => fmt::Display::fmt(e, f),
            Self::Prefetch(e) => fmt::Display::fmt(e, f),
            Self::Index(e) => fmt::Display::fmt(e, f),
            Self::Indexing(e) => fmt::Display::fmt(e, f),
            Self::Io(e) => match super::util::BlockGunzipper::intel_error_message(e) {
                Some(message) => f.write_str(message),
                None => fmt::Display::fmt(e, f),
            },
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::Header(e) => fmt::Display::fmt(e, f),
            Self::Line(e) => fmt::Display::fmt(e, f),
            Self::Unsupported(s) => f.write_str(s.unwrap_or_else(|| self.className())),
            Self::Validation(s, _) | Self::Bounds(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for SamReaderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Bam(e) => Some(e),
            Self::Htsget(e) => Some(e),
            Self::Prefetch(e) => Some(e),
            Self::Index(e) => Some(e),
            Self::Indexing(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::Record(e) => Some(e),
            Self::Header(e) => Some(e),
            Self::Line(e) => Some(e),
            Self::Validation(_, e) => Some(e.as_ref()),
            _ => None,
        }
    }
}
macro_rules! from_error {
    ($t:ty,$kind:ident) => {
        impl From<$t> for SamReaderError {
            fn from(e: $t) -> Self {
                Self::$kind(e)
            }
        }
    };
}
from_error!(BAMFileReaderError, Bam);
from_error!(HtsgetRequestError, Htsget);
from_error!(SAMRecordPrefetchError, Prefetch);
from_error!(BAMIndexError, Index);
from_error!(super::SAMException, Indexing);
from_error!(io::Error, Io);
from_error!(SAMRecordError, Record);
from_error!(SAMHeaderError, Header);
from_error!(SAMLineError, Line);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SamReaderType {
    CRAM_TYPE,
    BAM_TYPE,
    SAM_TYPE,
    BAM_CSI_TYPE,
    BAM_HTSGET_TYPE,
}
impl SamReaderType {
    pub const fn name(self) -> &'static str {
        match self {
            Self::CRAM_TYPE => "CRAM",
            Self::SAM_TYPE => "SAM",
            _ => "BAM",
        }
    }
    pub const fn fileExtension(self) -> &'static str {
        match self {
            Self::CRAM_TYPE => "cram",
            Self::SAM_TYPE => "sam",
            _ => "bam",
        }
    }
    pub const fn indexExtension(self) -> Option<&'static str> {
        match self {
            Self::CRAM_TYPE => Some("crai"),
            Self::BAM_TYPE => Some("bai"),
            Self::BAM_CSI_TYPE => Some("csi"),
            _ => None,
        }
    }
    pub fn hasValidFileExtension<'s>(self, name: impl Into<Option<&'s str>>) -> bool {
        name.into().is_some_and(|s| {
            s.strip_suffix(self.fileExtension())
                .is_some_and(|prefix| prefix.ends_with('.'))
        })
    }
}
impl From<BAMReaderType> for SamReaderType {
    fn from(t: BAMReaderType) -> Self {
        match t {
            BAMReaderType::BAM_TYPE => Self::BAM_TYPE,
            BAMReaderType::BAM_CSI_TYPE => Self::BAM_CSI_TYPE,
        }
    }
}
impl fmt::Display for SamReaderType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "TypeImpl{{name='{}', fileExtension='{}', indexExtension='{}'}}",
            self.name(),
            self.fileExtension(),
            self.indexExtension().unwrap_or("null")
        )
    }
}

// Dispatch once per scan. Keep the concrete iterator in the hot loop so
// that yielding each owned frame does not require a dynamic next call.
type TextResult = std::result::Result<(), Box<dyn std::error::Error>>;
type PackedText<'a> = dyn FnMut(&mut BAMFileIterator<'_, '_>) -> TextResult + 'a;

// Index validation calls next() without inspecting any record fields. Keep
// it on the same iterator so opening errors, lookahead failures and closure
// happen at their usual stages. Other readers retain ordinary next semantics.
trait ReadBackend: CloseableIterator<Item = Result<SAMRecord>> {
    fn try_close(&mut self) -> Result<()> {
        self.close();
        Ok(())
    }
    // CRAM decoders may use an auto-detected reader for another format.
    // Keep other readers on their current path and never consume a record
    // to simulate peeking when no native lookahead is available.
    fn try_has_next_cram(&mut self) -> Result<bool> {
        Ok(self.hasNext())
    }
    fn try_peek_cram(&mut self) -> Result<Option<&SAMRecord>> {
        Err(SamReaderError::Unsupported(Some(
            "CRAM lookahead requires a CRAM reader",
        )))
    }
    fn packed_text(&mut self, _write: &mut PackedText<'_>) -> Option<TextResult> {
        None
    }
    fn start_marking_inflate(&mut self) -> bool {
        false
    }
    fn reserve_output_tags(&mut self, _bytes: usize) {}
    fn advance_quality(
        &mut self,
        _pending: &mut Option<ReadQualityInput>,
        _metrics: QualityScan,
    ) -> Option<Result<ReadQualityInput>> {
        self.next().map(|r| r.map(ReadQualityInput::full))
    }
    fn advance_end(
        &mut self,
        _pending: &mut Option<(CompactReadEnd, bool)>,
        _tags: Option<&mut super::bam_file_reader::ReadEndTags>,
    ) -> Option<Result<ReadEndInput>> {
        self.next()
            .map(|r| r.map(|row| ReadEndInput::Full(Box::new(row))))
    }
    fn validate_next(&mut self) -> Result<()> {
        self.next().transpose().map(|_| ())
    }
}

impl ReadBackend for super::htsget_bam_file_reader::Tracked {
    fn try_close(&mut self) -> Result<()> {
        self.tryClose()
    }
}

impl ReadBackend for &mut super::CRAMIterator<'_> {
    fn try_has_next_cram(&mut self) -> Result<bool> {
        super::CRAMIterator::hasNext(self)
    }
    fn try_peek_cram(&mut self) -> Result<Option<&SAMRecord>> {
        self.peek_record()
    }
}
impl ReadBackend for super::CRAMIntervalIterator<'_> {
    fn try_has_next_cram(&mut self) -> Result<bool> {
        self.hasNext()
    }
    fn try_peek_cram(&mut self) -> Result<Option<&SAMRecord>> {
        self.peek_record()
    }
}

struct Plain<I>(I);
impl<I: Iterator> Iterator for Plain<I> {
    type Item = I::Item;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}
impl<I: CloseableIterator> CloseableIterator for Plain<I> {
    fn hasNext(&mut self) -> bool {
        self.0.hasNext()
    }
    fn close(&mut self) {
        self.0.close();
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        self.0.remove()
    }
}
impl<I: CloseableIterator<Item = Result<SAMRecord>>> ReadBackend for Plain<I> {}

struct Materialize<'r, 'input>(BAMFileIterator<'r, 'input>);
impl Iterator for Materialize<'_, '_> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|result| {
            let record = result?;
            record
                .intoReaderRecord()
                .map_err(|e| SamReaderError::from(BAMFileReaderError::from(e)))
        })
    }
}
impl CloseableIterator for Materialize<'_, '_> {
    fn hasNext(&mut self) -> bool {
        self.0.hasNext().unwrap_or(false)
    }
    fn close(&mut self) {
        self.0.close();
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Not supported: remove",
        )))
    }
}

impl ReadBackend for Materialize<'_, '_> {
    fn packed_text(&mut self, write: &mut PackedText<'_>) -> Option<TextResult> {
        if self.0.can_consume_text() {
            Some(write(&mut self.0))
        } else {
            None
        }
    }
    fn start_marking_inflate(&mut self) -> bool {
        self.0.start_marking_inflate()
    }
    fn reserve_output_tags(&mut self, bytes: usize) {
        self.0.reserve_output_tags(bytes);
    }
    fn advance_quality(
        &mut self,
        pending: &mut Option<ReadQualityInput>,
        metrics: QualityScan,
    ) -> Option<Result<ReadQualityInput>> {
        if pending.is_none() && !self.hasNext() {
            return None;
        }
        let prev = pending.take();
        let row = match self.0.advance_read_quality(pending, metrics) {
            Err(e) => {
                // advance_input installs a decoded row before validation.
                // Only a read/factory failure leaves the compact predecessor
                // in charge of lookahead on a subsequent next() call.
                if !self.hasNext() {
                    *pending = prev;
                }
                return Some(Err(e.into()));
            }
            Ok(r) => r,
        };
        if let Some(p) = prev {
            return Some(Ok(p));
        }
        row.map(|r| {
            r.intoReaderRecord()
                .map(ReadQualityInput::full)
                .map_err(|e| SamReaderError::from(BAMFileReaderError::from(e)))
        })
    }
    fn advance_end(
        &mut self,
        pending: &mut Option<(CompactReadEnd, bool)>,
        tags: Option<&mut super::bam_file_reader::ReadEndTags>,
    ) -> Option<Result<ReadEndInput>> {
        if pending.is_none() && !self.hasNext() {
            return None;
        }
        let prev = pending.take();
        let row = match self.0.advance_read_end(pending, tags) {
            Err(e) => {
                // Retain the compact predecessor on read failure, but not
                // if validation or eager decoding failed on its replacement.
                if !self.hasNext() {
                    *pending = prev;
                }
                return Some(Err(e.into()));
            }
            Ok(r) => r,
        };
        if let Some(p) = prev {
            return Some(Ok(ReadEndInput::Compact(p.0)));
        }
        row.map(|r| {
            r.intoReaderRecord()
                .map(|s| ReadEndInput::Full(Box::new(s)))
                .map_err(|e| SamReaderError::from(BAMFileReaderError::from(e)))
        })
    }
    fn validate_next(&mut self) -> Result<()> {
        let _ = self.0.next().transpose()?;
        Ok(())
    }
}

/// Fallible counterpart to the asserting iterator for readers that can
/// report parsing, indexing and I/O errors as well as record errors.
pub struct SamReadIterator<'r> {
    inner: Box<dyn ReadBackend + 'r>,
    checker: Option<SAMSortOrderChecker>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QualityScan {
    Name,
    Metrics,
    XtMetrics,
    ScalarMetrics,
    Alignment,
    PicardAlignment,
    PicardInserts,
    ScalarAlignment,
    ScalarInserts,
}

/// Coordinates for opposite-strand pairs on the same reference.
/// Insert-only projection may additionally supply a checked reference
/// span for a clipped or gapped read via ReadQualityInput::insert_span.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct MetricAlignment {
    pub start: i32,
    pub mate_start: i32,
    /// Positive MC reference span, or zero only with missing-MC projection.
    pub mate_length: i32,
    pub insert_size: i32,
    pub mapping_quality: i32,
    pub mate_quality: Option<i32>,
}

/// An owning, read-only name and quality projection. The compact encoding is
/// limited to checked primary BAM records. Other records retain their usual
/// lazy getters and secondary/supplementary flags.
pub struct ReadQualityInput(QualityFields);
enum QualityFields {
    Compact(Vec<u8>, usize),
    Packed {
        data: Vec<u8>,
        name_len: usize,
        quality_len: usize,
        flags: u16,
    },
    Aligned {
        frame: Vec<u8>,
        insert_span: Option<i32>,
        mate_length: i32,
        mate_quality: Option<i32>,
    },
    Full(Box<SAMRecord>),
}
/// Only returned by the quality-metrics iterator. Packed observations
/// are mapped primary pairs passing QC, with a complete sequence and
/// matching qualities. Failed projection always retains the SAM record.
#[doc(hidden)]
pub enum MetricQualityView<'a> {
    Full(&'a SAMRecord),
    Packed {
        flags: u16,
        bases: &'a [u8],
        qualities: &'a [u8],
    },
}

impl ReadQualityInput {
    fn full(record: SAMRecord) -> Self {
        Self(QualityFields::Full(Box::new(record)))
    }
    pub(super) fn compact(name: &str, qualities: &[u8]) -> Self {
        let mut data = Vec::with_capacity(name.len() + qualities.len());
        data.extend_from_slice(name.as_bytes());
        data.extend_from_slice(qualities);
        Self(QualityFields::Compact(data, name.len()))
    }
    pub(super) fn metric(payload: &[u8], name_len: usize, quality_len: usize, flags: u16) -> Self {
        Self(QualityFields::Packed {
            data: payload.to_vec(),
            name_len,
            quality_len,
            flags,
        })
    }
    // Keep the checked fixed header in the existing payload allocation
    // only for users of alignment metrics. A quality-only read carries no
    // optional coordinate fields through the lookahead iterator.
    pub(super) fn aligned(frame: &[u8], mate_length: i32, mate_quality: Option<i32>) -> Self {
        Self(QualityFields::Aligned {
            frame: frame.to_vec(),
            insert_span: None,
            mate_length,
            mate_quality,
        })
    }
    pub(super) fn with_insert_span(mut self, span: i32) -> Self {
        if let QualityFields::Aligned { insert_span, .. } = &mut self.0 {
            *insert_span = Some(span);
        }
        self
    }
    /// A checked reference span when the CIGAR is not a single match.
    #[doc(hidden)]
    pub fn insert_span(&self) -> Option<i32> {
        match &self.0 {
            QualityFields::Aligned { insert_span, .. } => *insert_span,
            _ => None,
        }
    }
    #[doc(hidden)]
    pub fn metric_alignment(&self) -> Option<MetricAlignment> {
        let QualityFields::Aligned {
            frame,
            mate_length,
            mate_quality,
            ..
        } = &self.0
        else {
            return None;
        };
        let fixed = frame.first_chunk::<32>()?;
        let int =
            |i: usize| i32::from_le_bytes([fixed[i], fixed[i + 1], fixed[i + 2], fixed[i + 3]]);
        Some(MetricAlignment {
            start: int(4) + 1,
            mate_start: int(24) + 1,
            mate_length: *mate_length,
            insert_size: int(28),
            mapping_quality: i32::from(fixed[9]),
            mate_quality: *mate_quality,
        })
    }
    #[doc(hidden)]
    pub fn metric_quality_view(&self) -> Option<MetricQualityView<'_>> {
        let (data, quality_len, flags) = match &self.0 {
            QualityFields::Compact(..) => return None,
            QualityFields::Full(record) => return Some(MetricQualityView::Full(record)),
            QualityFields::Packed {
                data,
                quality_len,
                flags,
                ..
            } => (data, *quality_len, *flags),
            QualityFields::Aligned { frame, .. } => {
                let fixed = frame.first_chunk::<32>()?;
                let n = u32::from_le_bytes(*fixed[16..].first_chunk::<4>()?);
                (
                    frame,
                    n as usize,
                    u16::from_le_bytes([fixed[14], fixed[15]]),
                )
            }
        };
        let (prefix, qualities) = data.split_at(data.len() - quality_len);
        let bases = &prefix[prefix.len() - quality_len.div_ceil(2)..];
        Some(MetricQualityView::Packed {
            flags,
            bases,
            qualities,
        })
    }
    pub fn isSecondaryOrSupplementary(&self) -> bool {
        match &self.0 {
            QualityFields::Compact(..)
            | QualityFields::Packed { .. }
            | QualityFields::Aligned { .. } => false,
            QualityFields::Full(record) => record.isSecondaryOrSupplementary(),
        }
    }
    pub fn getReadName(&self) -> Option<&str> {
        match &self.0 {
            QualityFields::Compact(data, n)
            | QualityFields::Packed {
                data, name_len: n, ..
            } => std::str::from_utf8(&data[..*n]).ok(),
            QualityFields::Aligned { frame, .. } => {
                let n = usize::from(frame[8]);
                std::str::from_utf8(&frame[32..32 + n - 1]).ok()
            }
            QualityFields::Full(record) => record.getReadName(),
        }
    }
    pub fn getBaseQualities(&self) -> Option<&[u8]> {
        match &self.0 {
            QualityFields::Compact(data, n) => Some(&data[*n..]),
            QualityFields::Packed {
                data, quality_len, ..
            } => Some(&data[data.len() - quality_len..]),
            QualityFields::Aligned { frame, .. } => {
                let len = u32::from_le_bytes(*frame[16..].first_chunk::<4>()?) as usize;
                Some(&frame[frame.len() - len..])
            }
            QualityFields::Full(record) => record.getBaseQualities(),
        }
    }
}
/// Keep the one-record lookahead inside the iterator, including when a
/// stream switches between projected records and ordinary BAM decoding.
pub struct ReadQualityIterator<'r> {
    records: SamReadIterator<'r>,
    pending: Option<ReadQualityInput>,
    metrics: QualityScan,
}
impl ReadQualityIterator<'_> {
    /// Opt in to alignment metrics for checked BWA rows with no MC.
    /// For these rows only, a zero mate length means to use signed TLEN.
    #[doc(hidden)]
    pub fn with_missing_mc_projection(mut self) -> Self {
        if self.metrics == QualityScan::Alignment {
            self.metrics = QualityScan::PicardAlignment;
        }
        self
    }

    /// For all-reads insert sizes only. A clipped or gapped reverse read
    /// must use insert_span() instead of the sequence length for its end.
    /// No adapter or base-level alignment metrics can consume this mode.
    #[doc(hidden)]
    pub fn with_insert_size_projection(mut self) -> Self {
        if self.metrics == QualityScan::PicardAlignment {
            self.metrics = QualityScan::PicardInserts;
        }
        self
    }

    /// Allow checked scalar tables with no MC, MQ or RG. Consumers
    /// handle signed TLEN and a missing mate quality independently.
    #[doc(hidden)]
    pub fn with_scalar_pair_projection(mut self) -> Self {
        self.metrics = match self.metrics {
            QualityScan::PicardAlignment => QualityScan::ScalarAlignment,
            QualityScan::PicardInserts => QualityScan::ScalarInserts,
            other => other,
        };
        self
    }

    /// Opt in to packed quality-only rows with a common BWA XT tag.
    /// The default iterator still exposes the full record on these rows.
    #[doc(hidden)]
    pub fn with_bwa_xt_projection(mut self) -> Self {
        if self.metrics == QualityScan::Metrics {
            self.metrics = QualityScan::XtMetrics;
        }
        self
    }

    /// Opt in to quality-only rows with fully checked scalar tags, including
    /// wider integer values. Never change the view for alignment consumers.
    #[doc(hidden)]
    pub fn with_scalar_quality_projection(mut self) -> Self {
        if self.metrics == QualityScan::XtMetrics {
            self.metrics = QualityScan::ScalarMetrics;
        }
        self
    }
}
impl Iterator for ReadQualityIterator<'_> {
    type Item = Result<ReadQualityInput>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.records.checker.is_some() {
            self.records.next().map(|r| r.map(ReadQualityInput::full))
        } else {
            self.records
                .inner
                .advance_quality(&mut self.pending, self.metrics)
        }
    }
}
/// Fields for single-use duplicate scoring. The ordinary compact
/// case is a primary mapped pair on one reference with a valid RG and no PG.
/// FragmentReadEndIterator can also return a compact unpaired row.
/// ProgramReadEndIterator additionally returns the original program ID.
pub struct CompactReadEnd {
    pub reference: i32,
    pub coordinate: i32,
    pub score: i16,
    pub reverse: bool,
    pub first: bool,
    pub key: String,
    pub group_len: usize,
}
pub enum ReadEndInput {
    Compact(CompactReadEnd),
    Full(Box<SAMRecord>),
}
/// Owning the underlying iterator prevents interleaving ordinary iteration
/// with a pending compact lookahead.
pub struct ReadEndIterator<'r> {
    records: SamReadIterator<'r>,
    pending: Option<(CompactReadEnd, bool)>,
    project: bool,
    checked_tags: Option<super::bam_file_reader::ReadEndTags>,
}
/// Read-end iteration that can additionally project primary unpaired reads.
/// The marker is true only for compact unpaired records. A Full record
/// always retains its own flags, regardless of the marker.
pub struct FragmentReadEndIterator<'r>(ReadEndIterator<'r>);
/// An opt-in read-end iterator that preserves the program ID of projected
/// rows, including empty program strings. For a Full row callers still
/// use the checked record getters, in their original order.
pub struct ProgramReadEndIterator<'r> {
    rows: FragmentReadEndIterator<'r>,
}
impl ProgramReadEndIterator<'_> {
    /// Private first pass of duplicate marking. Strict records outside the
    /// fully checked subset retain eager validation and error ordering.
    #[doc(hidden)]
    pub fn with_checked_mark_pairs(mut self) -> Self {
        if let Some(tags) = self.rows.0.checked_tags.as_mut() {
            tags.checked_mark_pairs = true;
        }
        self
    }

    /// Include an existing ASCII PG in the checked read-end view. An
    /// absent value remains distinct from a present, empty string.
    #[doc(hidden)]
    pub fn with_checked_mark_programs(mut self) -> Self {
        if let Some(tags) = self.rows.0.checked_tags.as_mut() {
            tags.checked_mark_programs = true;
        }
        self
    }

    /// Overlap one BGZF worker with eager validation on a private first
    /// pass over a local BAM. The reader must be discarded after this pass.
    #[doc(hidden)]
    pub fn with_mark_inflate(mut self) -> Self {
        if let Some(tags) = self.rows.0.checked_tags.as_mut() {
            tags.mark_inflate = true;
        }
        self
    }

    #[inline]
    pub fn hasNext(&mut self) -> bool {
        self.rows.hasNext()
    }
    #[inline]
    pub fn close(&mut self) {
        self.rows.close();
    }
}
impl Iterator for ProgramReadEndIterator<'_> {
    type Item = Result<(ReadEndInput, bool, Option<Box<str>>)>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let program = self.rows.0.checked_tags.as_mut()?.pending_program.take();
        let next = self.rows.next()?;
        match next {
            Ok((row, fragment)) => Some(Ok((row, fragment, program))),
            Err(error) => {
                // When lookahead failed before replacing a compact row, put
                // its ID back too. A later Full conversion failure may leave
                // a new compact row and its new ID, which must stay intact.
                if program.is_some() && self.rows.0.pending.is_some() {
                    if let Some(tags) = self.rows.0.checked_tags.as_mut() {
                        tags.pending_program = program;
                    }
                }
                Some(Err(error))
            }
        }
    }
}
impl<'r> FragmentReadEndIterator<'r> {
    /// Return a third field containing the PG value for compact rows.
    /// This does not relax validation or enable projection on other readers.
    pub fn with_program_ids(mut self) -> ProgramReadEndIterator<'r> {
        self.0
            .checked_tags
            .get_or_insert_with(Default::default)
            .capture_program = true;
        ProgramReadEndIterator { rows: self }
    }
    #[inline]
    pub fn hasNext(&mut self) -> bool {
        self.0.hasNext()
    }
    #[inline]
    pub fn close(&mut self) {
        self.0.close();
    }
}
impl Iterator for FragmentReadEndIterator<'_> {
    type Item = Result<(ReadEndInput, bool)>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        // The pending marker travels with the compact lookahead, including
        // when the underlying reader preserves that row after an error.
        let fragment = self.0.pending.as_ref().is_some_and(|p| p.1);
        self.0
            .next()
            .map(|result| result.map(|row| (row, fragment)))
    }
}
impl<'r> ReadEndIterator<'r> {
    /// Opt into checked multi-operation CIGARs and primary fragments for
    /// the coordinate-ordered sum-of-qualities pass. Projection still has
    /// to be enabled by the caller and supported by this reader.
    pub fn with_fragments(mut self) -> FragmentReadEndIterator<'r> {
        self.checked_tags
            .get_or_insert_with(Default::default)
            .fragments = true;
        FragmentReadEndIterator(self)
    }

    /// For an existing read-end projection, also consider common multi-operation
    /// CIGARs. This has no effect when projection was disabled by the caller
    /// or the input requires sort checks, full decoding or validation.
    pub fn with_cigar_projection(mut self) -> Self {
        self.checked_tags = Some(Default::default());
        self
    }

    pub fn hasNext(&mut self) -> bool {
        self.pending.is_some() || self.records.hasNext()
    }
    pub fn close(&mut self) {
        self.checked_tags = None;
        self.pending = None;
        self.records.close();
    }
}
impl Iterator for ReadEndIterator<'_> {
    type Item = Result<ReadEndInput>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.project {
            self.records
                .inner
                .advance_end(&mut self.pending, self.checked_tags.as_mut())
        } else {
            self.records
                .next()
                .map(|r| r.map(|s| ReadEndInput::Full(Box::new(s))))
        }
    }
}
impl<'r> SamReadIterator<'r> {
    /// Consume a fresh unfiltered iterator into its final output stream.
    /// Dropping the record before calling the sink matches write_final_sam_line.
    #[doc(hidden)]
    pub fn write_final_sam_lines<W: std::io::Write>(
        &mut self,
        writer: &mut super::util::AsciiWriter<W>,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        if self.checker.is_none() {
            if let Some(result) = self.inner.packed_text(&mut |input| {
                let mut line = String::new();
                // Stage each field in reusable storage. Only spans fully
                // overwritten for the current record reach the writer.
                let mut bases = [0; 256];
                let mut qualities = [0; 257];
                let mut suffix = [0; 337];
                for item in input {
                    let frame = item.map_err(SamReaderError::from)?;
                    line = SAMRecord::write_final_bam_line(
                        frame,
                        line,
                        &mut bases,
                        &mut qualities,
                        &mut suffix,
                        writer,
                    )?;
                }
                Ok(())
            }) {
                return result;
            }
        }
        let mut line = String::new();
        for item in self {
            line = item?.write_final_sam_line(line, writer)??;
        }
        Ok(())
    }

    pub fn into_read_qualities(self) -> ReadQualityIterator<'r> {
        ReadQualityIterator {
            records: self,
            pending: None,
            metrics: QualityScan::Name,
        }
    }
    /// Keep flags and packed bases for read-only cycle and quality metrics.
    /// The existing iterator remains responsible for lookahead and errors.
    #[doc(hidden)]
    pub fn into_metric_qualities(self) -> ReadQualityIterator<'r> {
        ReadQualityIterator {
            records: self,
            pending: None,
            metrics: QualityScan::Metrics,
        }
    }
    /// Also require checked mate fields for alignment and insert metrics.
    #[doc(hidden)]
    pub fn into_alignment_metrics(self) -> ReadQualityIterator<'r> {
        ReadQualityIterator {
            records: self,
            pending: None,
            metrics: QualityScan::Alignment,
        }
    }
    /// Overlap BGZF inflation with ordered validation on a private marking pass.
    #[doc(hidden)]
    pub fn start_marking_inflate(&mut self) -> bool {
        self.checker.is_none() && self.inner.start_marking_inflate()
    }
    /// Allocation hint for private streaming BAM transformations. Other
    /// formats and frames already decoded by lookahead need no changes.
    pub fn reserve_output_tags(&mut self, bytes: usize) {
        self.inner.reserve_output_tags(bytes);
    }
    /// Opt in to per-end reference length scoring on checked BAM frames.
    /// A full row must be scored normally by the consumer. Construct the
    /// projection before reading any rows so lookahead uses the same rule.
    #[doc(hidden)]
    pub fn into_mapped_length_ends(self) -> ProgramReadEndIterator<'r> {
        let mut rows = self.into_read_ends(true);
        let tags = rows.checked_tags.get_or_insert_with(Default::default);
        tags.score_reference_span = true;
        rows.with_fragments().with_program_ids()
    }

    pub fn into_read_ends(self, project: bool) -> ReadEndIterator<'r> {
        let project = project && self.checker.is_none();
        ReadEndIterator {
            records: self,
            pending: None,
            project,
            checked_tags: None,
        }
    }
    pub fn new(inner: impl CloseableIterator<Item = Result<SAMRecord>> + 'r) -> Self {
        Self {
            inner: Box::new(Plain(inner)),
            checker: None,
        }
    }
    pub(super) fn from_htsget(it: super::htsget_bam_file_reader::Tracked) -> Self {
        Self {
            inner: Box::new(it),
            checker: None,
        }
    }
    /// Release this cursor and expose any htsget block retrieval failure
    /// encountered while closing the remaining response streams. Other
    /// backends retain their existing close behavior.
    pub fn tryClose(&mut self) -> Result<()> {
        self.inner.try_close()
    }
    pub(super) fn from_cram(it: &'r mut super::CRAMIterator<'_>) -> Self {
        Self {
            inner: Box::new(it),
            checker: None,
        }
    }
    pub(super) fn from_cram_interval(it: super::CRAMIntervalIterator<'r>) -> Self {
        Self {
            inner: Box::new(it),
            checker: None,
        }
    }
    pub(crate) fn try_has_next_cram(&mut self) -> Result<bool> {
        self.inner.try_has_next_cram()
    }
    pub(crate) fn try_peek_cram(&mut self) -> Result<Option<&SAMRecord>> {
        self.inner.try_peek_cram()
    }
    pub(super) fn from_bam(it: BAMFileIterator<'r, '_>) -> Self {
        Self {
            inner: Box::new(Materialize(it)),
            checker: None,
        }
    }
    pub(super) fn validate_next(&mut self) -> Result<()> {
        if self.checker.is_some() {
            self.next().transpose().map(|_| ())
        } else {
            self.inner.validate_next()
        }
    }
    pub fn assertSorted(&mut self, order: impl Into<Option<SortOrder>>) -> &mut Self {
        self.checker = Some(SAMSortOrderChecker::new(order));
        self
    }
    pub fn hasNext(&mut self) -> bool {
        self.inner.hasNext()
    }
    pub fn close(&mut self) {
        self.inner.close();
    }
    pub fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        self.inner.remove()
    }
    fn validate(&mut self, record: SAMRecord) -> Result<SAMRecord> {
        if let Some(checker) = self.checker.as_mut() {
            if let Some(
                order @ (SortOrder::coordinate | SortOrder::queryname | SortOrder::duplicate),
            ) = checker.getSortOrder()
            {
                if let (false, Some(previous)) = checker.checkAndReplace(record.clone())? {
                    return Err(SamReaderError::illegal_state(format!(
                        "Record {} should come after {} when sorting with {order} ordering.",
                        previous.getSAMString()?,
                        record.getSAMString()?
                    )));
                }
            }
        }
        Ok(record)
    }
}
impl Iterator for SamReadIterator<'_> {
    type Item = Result<SAMRecord>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        // A validation-free iterator can return its backend's record in
        // place. Do not move the full record through validate and and_then.
        if self.checker.is_none() {
            return self.inner.next();
        }
        let item = self.inner.next()?;
        Some(item.and_then(|record| self.validate(record)))
    }
}
impl CloseableIterator for SamReadIterator<'_> {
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

/// Cached BAI and CSI expose a common browseable index. A disk-only BAI
/// still permits span queries through getIndex.
pub trait SamReaderIndexing<'input> {
    fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'input)>;
    fn hasBrowseableIndex(&mut self) -> Result<bool>;
    fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'input> + 'input)>;
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<SamReadIterator<'_>>;
    fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan>;
}

pub trait PrimitiveSamReader<'input>: SamReaderIndexing<'input> {
    fn r#type(&mut self) -> Result<SamReaderType>;
    fn hasIndex(&self) -> bool;
    fn isQueryable(&self) -> bool {
        self.hasIndex()
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader>;
    /// Share the current header when the reader has an owned handle.
    /// Custom readers can omit this and use header snapshots in mergers.
    fn getSharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        None
    }
    fn getIterator(&mut self) -> Result<SamReadIterator<'_>>;
    fn getIteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<SamReadIterator<'_>> {
        self.iteratorForSpan(span)
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'_>>;
    fn queryAlignmentStart(&mut self, sequence: &str, start: i32) -> Result<SamReadIterator<'_>>;
    fn queryUnmapped(&mut self) -> Result<SamReadIterator<'_>>;
    fn close(&mut self) -> Result<()>;
    fn getValidationStringency(&self) -> ValidationStringency;
}
pub trait ReaderImplementation<'input>: PrimitiveSamReader<'input> {
    fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool);
    fn enableIndexCaching(&mut self, enabled: bool) -> Result<()>;
    fn enableIndexMemoryMapping(&mut self, enabled: bool) -> Result<()>;
    fn enableCrcChecking(&mut self, enabled: bool);
    fn setSAMRecordFactory(&mut self, factory: Factory);
    fn setValidationStringency(&mut self, policy: ValidationStringency);
}

macro_rules! reader_options {
    ($reader:ident) => {
        impl<'a> ReaderImplementation<'a> for $reader<'a> {
            fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool) {
                Self::enableFileSource(self, reader, enabled);
            }
            fn enableIndexCaching(&mut self, enabled: bool) -> Result<()> {
                Self::enableIndexCaching(self, enabled)?;
                Ok(())
            }
            fn enableIndexMemoryMapping(&mut self, enabled: bool) -> Result<()> {
                Self::enableIndexMemoryMapping(self, enabled)?;
                Ok(())
            }
            fn enableCrcChecking(&mut self, enabled: bool) {
                Self::enableCrcChecking(self, enabled);
            }
            fn setSAMRecordFactory(&mut self, factory: Factory) {
                Self::setSAMRecordFactory(self, factory);
            }
            fn setValidationStringency(&mut self, policy: ValidationStringency) {
                Self::setValidationStringency(self, policy);
            }
        }
    };
}
reader_options!(SAMTextReader);
reader_options!(BAMFileReader);

impl<'a> SamReaderIndexing<'a> for BAMFileReader<'a> {
    fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        Ok(Self::getIndex(self)?)
    }
    fn hasBrowseableIndex(&mut self) -> Result<bool> {
        Ok(Self::hasBrowseableIndex(self)?)
    }
    fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        Ok(Self::getBrowseableIndex(self)?)
    }
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_bam(Self::getIteratorForSpan(
            self, span,
        )?))
    }
    fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan> {
        Ok(Self::getFilePointerSpanningReads(self))
    }
}
impl<'a> PrimitiveSamReader<'a> for BAMFileReader<'a> {
    fn r#type(&mut self) -> Result<SamReaderType> {
        Ok(Self::r#type(self)?.into())
    }
    fn hasIndex(&self) -> bool {
        Self::hasIndex(self)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        Self::getFileHeader(self)
    }
    fn getSharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        self.sharedFileHeader()
    }
    fn getIterator(&mut self) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_bam(Self::getIterator(self)?))
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_bam(Self::query(
            self, intervals, contained,
        )?))
    }
    fn queryAlignmentStart(&mut self, sequence: &str, start: i32) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_bam(Self::queryAlignmentStart(
            self, sequence, start,
        )?))
    }
    fn queryUnmapped(&mut self) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_bam(Self::queryUnmapped(self)?))
    }
    fn close(&mut self) -> Result<()> {
        Ok(Self::close(self)?)
    }
    fn getValidationStringency(&self) -> ValidationStringency {
        Self::getValidationStringency(self)
    }
}

impl<'a> SamReaderIndexing<'a> for SAMTextReader<'a> {
    fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        Self::getIndex(self)
    }
    fn hasBrowseableIndex(&mut self) -> Result<bool> {
        Self::hasBrowseableIndex(self)
    }
    fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        Self::getBrowseableIndex(self)
    }
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::new(Self::getIteratorForSpan(self, span)?))
    }
    fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan> {
        Self::getFilePointerSpanningReads(self)
    }
}
impl<'a> PrimitiveSamReader<'a> for SAMTextReader<'a> {
    fn r#type(&mut self) -> Result<SamReaderType> {
        Ok(SAMTextReader::r#type(self))
    }
    fn hasIndex(&self) -> bool {
        Self::hasIndex(self)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        Some(Self::getFileHeader(self))
    }
    fn getSharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        Some(self.sharedFileHeader())
    }
    fn getIterator(&mut self) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::new(Self::getIterator(self)?))
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::new(Self::query(
            self, intervals, contained,
        )?))
    }
    fn queryAlignmentStart(&mut self, sequence: &str, start: i32) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::new(Self::queryAlignmentStart(
            self, sequence, start,
        )?))
    }
    fn queryUnmapped(&mut self) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::new(Self::queryUnmapped(self)?))
    }
    fn close(&mut self) -> Result<()> {
        Self::close(self);
        Ok(())
    }
    fn getValidationStringency(&self) -> ValidationStringency {
        Self::getValidationStringency(self)
    }
}

/// A SAM-level view of a concrete reader. Resource descriptions are supplied
/// by the opener, allowing local paths and custom stream identifiers.
pub trait SamReader<'input>: SamReaderIndexing<'input> {
    fn getFileHeader(&self) -> Option<&SAMFileHeader>;
    /// Share the current header when the reader has an owned handle.
    /// Custom readers can omit this and use header snapshots in mergers.
    fn getSharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        None
    }
    fn r#type(&mut self) -> Result<SamReaderType>;
    fn getResourceDescription(&self) -> &str;
    fn isQueryable(&self) -> bool {
        self.hasIndex()
    }
    fn hasIndex(&self) -> bool;
    fn indexing(&mut self) -> &mut dyn SamReaderIndexing<'input>;
    fn iterator(&mut self) -> Result<SamReadIterator<'_>>;
    fn close(&mut self) -> Result<()>;
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'_>>;
    fn querySequence(
        &mut self,
        sequence: &str,
        start: i32,
        end: i32,
        contained: bool,
    ) -> Result<SamReadIterator<'_>> {
        let header = self
            .getFileHeader()
            .ok_or_else(|| SamReaderError::illegal_state("File reader is closed"))?;
        // Unlike the primitive BAM reader, the adapter constructs a checked
        // interval even when the requested reference name is unknown.
        let interval = QueryInterval::new(header.getSequenceIndex(sequence), start, end)
            .map_err(SamReaderError::illegal_argument)?;
        self.query(&[interval], contained)
    }
    fn queryOverlapping(&mut self, intervals: &[QueryInterval]) -> Result<SamReadIterator<'_>> {
        self.query(intervals, false)
    }
    fn queryContained(&mut self, intervals: &[QueryInterval]) -> Result<SamReadIterator<'_>> {
        self.query(intervals, true)
    }
    fn queryOverlappingSequence(
        &mut self,
        sequence: &str,
        start: i32,
        end: i32,
    ) -> Result<SamReadIterator<'_>> {
        self.querySequence(sequence, start, end, false)
    }
    fn queryContainedSequence(
        &mut self,
        sequence: &str,
        start: i32,
        end: i32,
    ) -> Result<SamReadIterator<'_>> {
        self.querySequence(sequence, start, end, true)
    }
    fn queryUnmapped(&mut self) -> Result<SamReadIterator<'_>>;
    fn queryAlignmentStart(&mut self, sequence: &str, start: i32) -> Result<SamReadIterator<'_>>;
    fn queryMate(&mut self, record: &SAMRecord) -> Result<Option<SAMRecord>> {
        if !record.getReadPairedFlag() {
            return Err(SamReaderError::illegal_argument(
                "queryMate called for unpaired read.",
            ));
        }
        let first = record.getFirstOfPairFlag()?;
        if first == record.getSecondOfPairFlag()? {
            return Err(SamReaderError::illegal_argument(
                "SAMRecord must be either first and second of pair, but not both.",
            ));
        }
        let mut it = if record.getMateReferenceIndex()? == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            self.queryUnmapped()?
        } else {
            self.queryAlignmentStart(
                record.getMateReferenceName(),
                record.getMateAlignmentStart(),
            )?
        };
        let result = find_mate(record, first, &mut it);
        it.close();
        result
    }
}

fn find_mate(
    record: &SAMRecord,
    first: bool,
    it: &mut SamReadIterator<'_>,
) -> Result<Option<SAMRecord>> {
    let mut mate = None;
    let name = record.getReadName();
    for result in it {
        let next = result?;
        if !next.getReadPairedFlag() {
            if next.getReadName() == name {
                return Err(SAMRecordError::Format(format!(
                    "Paired and unpaired reads with same name: {}",
                    name.unwrap_or("null")
                ))
                .into());
            }
            continue;
        }
        if if first {
            next.getFirstOfPairFlag()?
        } else {
            next.getSecondOfPairFlag()?
        } {
            continue;
        }
        if next.getReadName() == name {
            if mate.is_some() {
                return Err(SAMRecordError::Format(format!(
                    "Multiple SAMRecord with read name {} for {} end.",
                    name.unwrap_or("null"),
                    if first { "second" } else { "first" }
                ))
                .into());
            }
            mate = Some(next);
        }
    }
    Ok(mate)
}

pub struct PrimitiveSamReaderToSamReaderAdapter<R> {
    reader: R,
    description: String,
}
impl<R> PrimitiveSamReaderToSamReaderAdapter<R> {
    pub fn new(reader: R, resource: impl Into<String>) -> Self {
        Self {
            reader,
            description: resource.into(),
        }
    }
    pub fn underlyingReader(&mut self) -> &mut R {
        &mut self.reader
    }
    pub fn intoInner(self) -> R {
        self.reader
    }
}
impl<'a, R: PrimitiveSamReader<'a>> SamReaderIndexing<'a>
    for PrimitiveSamReaderToSamReaderAdapter<R>
{
    fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        self.reader.getIndex()
    }
    fn hasBrowseableIndex(&mut self) -> Result<bool> {
        self.reader.hasBrowseableIndex()
    }
    fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        self.reader.getBrowseableIndex()
    }
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<SamReadIterator<'_>> {
        self.reader.getIteratorForSpan(span)
    }
    fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan> {
        self.reader.getFilePointerSpanningReads()
    }
}
impl<'a, R: PrimitiveSamReader<'a>> SamReader<'a> for PrimitiveSamReaderToSamReaderAdapter<R> {
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.reader.getFileHeader()
    }
    fn getSharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        self.reader.getSharedFileHeader()
    }
    fn r#type(&mut self) -> Result<SamReaderType> {
        self.reader.r#type()
    }
    fn getResourceDescription(&self) -> &str {
        &self.description
    }
    fn isQueryable(&self) -> bool {
        self.reader.isQueryable()
    }
    fn hasIndex(&self) -> bool {
        self.reader.hasIndex()
    }
    fn indexing(&mut self) -> &mut dyn SamReaderIndexing<'a> {
        self
    }
    fn iterator(&mut self) -> Result<SamReadIterator<'_>> {
        self.reader.getIterator()
    }
    fn close(&mut self) -> Result<()> {
        self.reader.close()
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'_>> {
        self.reader.query(intervals, contained)
    }
    fn queryUnmapped(&mut self) -> Result<SamReadIterator<'_>> {
        self.reader.queryUnmapped()
    }
    fn queryAlignmentStart(&mut self, sequence: &str, start: i32) -> Result<SamReadIterator<'_>> {
        self.reader.queryAlignmentStart(sequence, start)
    }
}

impl super::BAMIndexer<'_> {
    /// Build a BAI using the reader's own header. Enable file sources before
    /// reading so that each placed record carries its original BAM span.
    /// The reader remains open and belongs to the caller.
    pub fn createIndexFromReader(
        reader: &mut dyn SamReader<'_>,
        output: impl AsRef<std::path::Path>,
    ) -> Result<()> {
        Self::createIndexFromReaderWithLog(reader, output, None)
    }

    /// Report progress after each million records fetched. Errors returned by
    /// the reader are propagated before the corresponding record is indexed.
    pub fn createIndexFromReaderWithLog(
        reader: &mut dyn SamReader<'_>,
        output: impl AsRef<std::path::Path>,
        log: Option<&super::util::Log>,
    ) -> Result<()> {
        let header = reader
            .getFileHeader()
            .ok_or_else(|| SamReaderError::illegal_state("File reader is closed"))?;
        let indexer = Self::fromFile(output, header)?;
        indexer.index_records(reader.iterator()?, log)
    }
}
