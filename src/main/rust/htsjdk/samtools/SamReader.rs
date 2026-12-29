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
    bam_file_reader::ReadEndScan,
    util::{
        htsget::HtsgetRequestError, BinaryCodec, CloseableIterator, IteratorError,
        SAMRecordPrefetchError,
    },
    BAMFileIterator, BAMFileReader, BAMFileReaderError, BAMFileSpan, BAMIndex, BAMIndexError,
    BAMReaderIndex, BAMReaderType, CRAMIntervalIterator, CRAMIterator, QueryInterval,
    SAMFileHeader, SAMHeaderError, SAMLineError, SAMRecord, SAMRecordError, SAMRecordFactory,
    SAMSortOrderChecker, SAMTextReader, SortOrder, ValidationStringency,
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
            Self::Io(e) => BinaryCodec::read_exception_class(e)
                .unwrap_or("htsjdk.samtools.util.RuntimeIOException"),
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
            Self::Io(e) => BinaryCodec::read_message(e),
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
            Self::Io(e) => fmt::Display::fmt(e, f),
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

// Index validation calls next() without inspecting any record fields. Keep
// it on the same iterator so opening errors, lookahead failures and closure
// happen at their usual stages. Other readers retain ordinary next semantics.
trait ReadBackend: CloseableIterator<Item = Result<SAMRecord>> {
    fn start_validation(&mut self) -> Option<Arc<SAMFileHeader>> {
        None
    }
    fn validation_frames(&mut self, _reference: Option<i32>) -> Option<Vec<u8>> {
        None
    }
    fn warn_validation_end(&mut self) {}
    fn is_bam(&self) -> bool {
        false
    }
    fn take_batch(&mut self, _reference: i32, _limit: usize) -> Option<super::RecordBatch> {
        None
    }
    fn reserve_output_tags(&mut self, _bytes: usize) {}
    fn advance_quality(
        &mut self,
        _pending: &mut Option<ReadQualityInput>,
        _scan: QualityScan,
    ) -> Option<Result<ReadQualityInput>> {
        self.next()
            .map(|r| r.map(|row| ReadQualityInput::full(Box::new(row))))
    }
    fn advance_end(
        &mut self,
        _pending: &mut Option<(CompactReadEnd, bool)>,
        _scan: Option<ReadEndScan>,
    ) -> Option<Result<ReadEndInput>> {
        self.next()
            .map(|r| r.map(|row| ReadEndInput::Full(Box::new(row))))
    }
    fn validate_next(&mut self) -> Result<()> {
        self.next().transpose().map(|_| ())
    }
    /// HTSJDK's hasNext, which can fail for a CRAM file. `hasNext` keeps this error for `next`.
    fn try_has_next(&mut self) -> Result<bool> {
        Ok(self.hasNext())
    }
}

/// An iterator over a CRAM file, whose `hasNext` decodes the next container.
pub(super) trait CramRecords: CloseableIterator<Item = Result<SAMRecord>> {
    fn try_has_next(&mut self) -> Result<bool>;
}
impl CramRecords for &mut CRAMIterator<'_> {
    fn try_has_next(&mut self) -> Result<bool> {
        CRAMIterator::hasNext(self)
    }
}
impl CramRecords for CRAMIntervalIterator<'_> {
    fn try_has_next(&mut self) -> Result<bool> {
        CRAMIntervalIterator::hasNext(self)
    }
}
struct Cram<I>(I);
impl<I: Iterator> Iterator for Cram<I> {
    type Item = I::Item;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}
impl<I: CloseableIterator> CloseableIterator for Cram<I> {
    fn hasNext(&mut self) -> bool {
        CloseableIterator::hasNext(&mut self.0)
    }
    fn close(&mut self) {
        CloseableIterator::close(&mut self.0);
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        CloseableIterator::remove(&mut self.0)
    }
}
impl<I: CramRecords> ReadBackend for Cram<I> {
    fn try_has_next(&mut self) -> Result<bool> {
        self.0.try_has_next()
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
        // Only the public Iterator item needs an owned SAMRecord.
        self.0
            .next()
            .map(|row| Ok(*row?.into_boxed_reader_record()))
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

impl Materialize<'_, '_> {
    // Equivalence: EQH-READ-END-PROJECTION
    /// HTSJDK keeps the next record if the one after it cannot be read, but not if that one
    /// fails its validation: then it is the next record itself.
    fn keep_after_failure<T>(&mut self, pending: &mut Option<T>, previous: Option<T>) {
        if !self.hasNext() {
            *pending = previous;
        }
    }
}
impl ReadBackend for Materialize<'_, '_> {
    fn start_validation(&mut self) -> Option<Arc<SAMFileHeader>> {
        self.0.start_validation()
    }
    fn validation_frames(&mut self, reference: Option<i32>) -> Option<Vec<u8>> {
        self.0.validation_frames(reference)
    }
    fn warn_validation_end(&mut self) {
        self.0.warn_validation_end()
    }
    fn is_bam(&self) -> bool {
        true
    }
    fn take_batch(&mut self, reference: i32, limit: usize) -> Option<super::RecordBatch> {
        self.0.take_batch(reference, limit)
    }
    fn reserve_output_tags(&mut self, bytes: usize) {
        self.0.reserve_output_tags(bytes);
    }
    fn advance_quality(
        &mut self,
        pending: &mut Option<ReadQualityInput>,
        scan: QualityScan,
    ) -> Option<Result<ReadQualityInput>> {
        if pending.is_none() && !self.hasNext() {
            return None;
        }
        let prev = pending.take();
        let row = match self.0.advance_read_quality(pending, scan) {
            Err(e) => {
                self.keep_after_failure(pending, prev);
                return Some(Err(e.into()));
            }
            Ok(r) => r,
        };
        if let Some(p) = prev {
            return Some(Ok(p));
        }
        row.map(|r| Ok(ReadQualityInput::full(r.into_boxed_reader_record())))
    }
    fn advance_end(
        &mut self,
        pending: &mut Option<(CompactReadEnd, bool)>,
        scan: Option<ReadEndScan>,
    ) -> Option<Result<ReadEndInput>> {
        if pending.is_none() && !self.hasNext() {
            return None;
        }
        let prev = pending.take();
        let row = match self.0.advance_read_end(pending, scan) {
            Err(e) => {
                self.keep_after_failure(pending, prev);
                return Some(Err(e.into()));
            }
            Ok(r) => r,
        };
        if let Some((p, _)) = prev {
            return Some(Ok(ReadEndInput::Compact(p)));
        }
        row.map(|r| Ok(ReadEndInput::Full(r.into_boxed_reader_record())))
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
// Equivalence: EQH-QUALITY-PROJECTION
/// What a scan for qualities needs of a record
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum QualityScan {
    Name,
    Metrics,
    Alignment,
}

// Equivalence: EQH-QUALITY-PROJECTION
/// Checked coordinates for one positive-length M, an opposite-strand
/// mapped mate on the same reference, and a valid single-match MC.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct MetricAlignment {
    pub start: i32,
    pub mate_start: i32,
    pub mate_length: i32,
    pub insert_size: i32,
    pub mapping_quality: i32,
    pub mate_quality: Option<i32>,
}

// Equivalence: EQH-QUALITY-PROJECTION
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
        mate_length: i32,
        mate_quality: Option<i32>,
    },
    Full(Box<SAMRecord>),
}
// Equivalence: EQH-QUALITY-PROJECTION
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
    fn full(record: Box<SAMRecord>) -> Self {
        Self(QualityFields::Full(record))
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
            mate_length,
            mate_quality,
        })
    }
    #[doc(hidden)]
    pub fn metric_alignment(&self) -> Option<MetricAlignment> {
        let QualityFields::Aligned {
            frame,
            mate_length,
            mate_quality,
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
    /// A damaged name of a full record is an error here and None from `getReadName`.
    pub fn tryGetReadName(&self) -> std::result::Result<Option<&str>, SAMRecordError> {
        match &self.0 {
            QualityFields::Full(record) => record.tryGetReadName(),
            _ => Ok(self.getReadName()),
        }
    }
    /// Damaged qualities of a full record are an error here and None from `getBaseQualities`.
    pub fn tryGetBaseQualities(&self) -> std::result::Result<Option<&[u8]>, SAMRecordError> {
        match &self.0 {
            QualityFields::Full(record) => record.tryGetBaseQualities(),
            _ => Ok(self.getBaseQualities()),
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
    scan: QualityScan,
}
impl Iterator for ReadQualityIterator<'_> {
    type Item = Result<ReadQualityInput>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.records.checker.is_some() {
            self.records
                .next()
                .map(|r| r.map(|row| ReadQualityInput::full(Box::new(row))))
        } else {
            self.records
                .inner
                .advance_quality(&mut self.pending, self.scan)
        }
    }
}
// Equivalence: EQH-READ-END-PROJECTION
/// Fields for the single-use sum-of-qualities pass. The compact case is
/// a primary mapped pair on one reference with a valid RG. A
/// FragmentReadEndIterator also returns primary mapped reads without a mate.
pub struct CompactReadEnd {
    pub reference: i32,
    pub alignment_start: i32,
    /// The unclipped position of the 5' end.
    pub coordinate: i32,
    pub score: i16,
    pub reverse: bool,
    pub first: bool,
    pub key: String,
    pub group_len: usize,
    /// The value of the PG tag. Neighbours with the same value share it.
    pub program: Option<Arc<str>>,
}
pub enum ReadEndInput {
    Compact(CompactReadEnd),
    Full(Box<SAMRecord>),
}
/// Owning the underlying iterator prevents interleaving ordinary iteration
/// with a pending compact lookahead.
pub struct ReadEndIterator<'r> {
    records: SamReadIterator<'r>,
    /// The next compact row and whether it is a fragment
    pending: Option<(CompactReadEnd, bool)>,
    project: bool,
    scan: Option<ReadEndScan>,
}
/// Read ends that can also be primary unpaired reads. The marker is true
/// only for a compact unpaired read. A full record has its own flags,
/// whatever the marker says.
pub struct FragmentReadEndIterator<'r>(ReadEndIterator<'r>);
/// Read ends with the value of the PG tag of compact rows, which can be
/// empty. For a full row the caller asks the checked getters.
pub struct ProgramReadEndIterator<'r> {
    rows: FragmentReadEndIterator<'r>,
}
impl ProgramReadEndIterator<'_> {
    pub fn hasNext(&mut self) -> bool {
        self.rows.hasNext()
    }
    pub fn close(&mut self) {
        self.rows.close();
    }
}
impl Iterator for ProgramReadEndIterator<'_> {
    type Item = Result<(ReadEndInput, bool, Option<Box<str>>)>;
    fn next(&mut self) -> Option<Self::Item> {
        let next = self.rows.next()?;
        Some(next.map(|(row, fragment)| {
            let program = match &row {
                ReadEndInput::Compact(row) => row.program.as_deref().map(Box::from),
                ReadEndInput::Full(_) => None,
            };
            (row, fragment, program)
        }))
    }
}
impl<'r> FragmentReadEndIterator<'r> {
    /// Also take compact rows with a PG tag and return its value.
    pub fn with_program_ids(mut self) -> ProgramReadEndIterator<'r> {
        self.0
            .scan
            .get_or_insert_with(Default::default)
            .capture_program = true;
        ProgramReadEndIterator { rows: self }
    }
    pub fn hasNext(&mut self) -> bool {
        self.0.hasNext()
    }
    pub fn close(&mut self) {
        self.0.close();
    }
}
impl Iterator for FragmentReadEndIterator<'_> {
    type Item = Result<(ReadEndInput, bool)>;
    fn next(&mut self) -> Option<Self::Item> {
        let fragment = self.0.pending.as_ref().is_some_and(|p| p.1);
        self.0
            .next()
            .map(|result| result.map(|row| (row, fragment)))
    }
}
impl<'r> ReadEndIterator<'r> {
    /// Also take pairs with a CIGAR of several operations and primary
    /// unpaired reads. A row with a PG tag comes as a full record. This has
    /// no effect if the caller or the reader does not allow compact rows.
    pub fn with_fragments(mut self) -> FragmentReadEndIterator<'r> {
        self.scan.get_or_insert_with(Default::default).fragments = true;
        FragmentReadEndIterator(self)
    }
    /// Also take pairs with a CIGAR of several operations. A row with a PG
    /// tag comes as a full record. This has no effect if the caller or the
    /// reader does not allow compact rows.
    pub fn with_cigar_projection(mut self) -> Self {
        self.scan = Some(ReadEndScan::default());
        self
    }
    pub fn hasNext(&mut self) -> bool {
        self.pending.is_some() || self.records.hasNext()
    }
    pub fn close(&mut self) {
        self.pending = None;
        self.records.close();
    }
}
impl Iterator for ReadEndIterator<'_> {
    type Item = Result<ReadEndInput>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.project {
            self.records.inner.advance_end(&mut self.pending, self.scan)
        } else {
            self.records
                .next()
                .map(|r| r.map(|s| ReadEndInput::Full(Box::new(s))))
        }
    }
}
impl<'r> SamReadIterator<'r> {
    // Equivalence: EQH-VALIDATION-BATCHES
    pub(super) fn start_validation(&mut self) -> Option<Arc<SAMFileHeader>> {
        if self.checker.is_some() {
            None
        } else {
            self.inner.start_validation()
        }
    }
    pub(super) fn validation_frames(&mut self, reference: Option<i32>) -> Option<Vec<u8>> {
        self.inner.validation_frames(reference)
    }
    pub(super) fn warn_validation_end(&mut self) {
        self.inner.warn_validation_end()
    }
    pub fn is_bam(&self) -> bool {
        self.inner.is_bam()
    }

    // Equivalence: EQH-BAM-METRIC-BATCH
    /// For a private sequential pass only. Consume batches in order with
    /// RecordBatch::visit and abandon the scan on the first error. None
    /// consumes nothing: call next() normally, including to check for EOF.
    pub fn take_batch(&mut self, reference: i32, limit: usize) -> Option<super::RecordBatch> {
        if self.checker.is_some() {
            return None;
        }
        self.inner.take_batch(reference, limit)
    }

    /// Allocation hint for private streaming BAM transformations. Other
    /// formats and frames already decoded by lookahead need no changes.
    pub fn reserve_output_tags(&mut self, bytes: usize) {
        self.inner.reserve_output_tags(bytes);
    }
    /// Write the rest of the records as lines, for the last use of them.
    #[doc(hidden)]
    pub fn write_final_sam_lines<W: std::io::Write>(
        &mut self,
        writer: &mut super::util::AsciiWriter<W>,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut line = String::new();
        for item in self {
            line = item?.write_final_sam_line(line, writer)??;
        }
        Ok(())
    }
    fn read_qualities(self, scan: QualityScan) -> ReadQualityIterator<'r> {
        ReadQualityIterator {
            records: self,
            pending: None,
            scan,
        }
    }
    /// Names and qualities only
    pub fn into_read_qualities(self) -> ReadQualityIterator<'r> {
        self.read_qualities(QualityScan::Name)
    }
    /// Keep the flags and the packed bases, too, for metrics by cycle and quality.
    #[doc(hidden)]
    pub fn into_metric_qualities(self) -> ReadQualityIterator<'r> {
        self.read_qualities(QualityScan::Metrics)
    }
    /// Also check the fields of the mate, for metrics of alignments and inserts.
    #[doc(hidden)]
    pub fn into_alignment_metrics(self) -> ReadQualityIterator<'r> {
        self.read_qualities(QualityScan::Alignment)
    }
    /// Score each end by the length of its alignment. The caller has to score
    /// the full rows. Take this before the first record is read.
    #[doc(hidden)]
    pub fn into_mapped_length_ends(self) -> ProgramReadEndIterator<'r> {
        let mut rows = self.into_read_ends(true);
        rows.scan = Some(ReadEndScan {
            score_reference_span: true,
            ..ReadEndScan::default()
        });
        rows.with_fragments().with_program_ids()
    }
    pub fn into_read_ends(self, project: bool) -> ReadEndIterator<'r> {
        let project = project && self.checker.is_none();
        ReadEndIterator {
            records: self,
            pending: None,
            project,
            scan: None,
        }
    }
    pub fn new(inner: impl CloseableIterator<Item = Result<SAMRecord>> + 'r) -> Self {
        Self {
            inner: Box::new(Plain(inner)),
            checker: None,
        }
    }
    pub(super) fn from_bam(it: BAMFileIterator<'r, '_>) -> Self {
        Self {
            inner: Box::new(Materialize(it)),
            checker: None,
        }
    }
    pub(super) fn from_cram(it: impl CramRecords + 'r) -> Self {
        Self {
            inner: Box::new(Cram(it)),
            checker: None,
        }
    }
    /// `hasNext` with the error that HTSJDK's throws. Only CRAM files have one: the next container
    /// is decoded here. The error is not kept, so the next question reads on in the stream, as in
    /// HTSJDK. `hasNext` itself keeps it for `next`.
    pub fn try_has_next(&mut self) -> Result<bool> {
        self.inner.try_has_next()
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
    fn validate(&mut self, record: &SAMRecord) -> Result<()> {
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
        Ok(())
    }
}
impl Iterator for SamReadIterator<'_> {
    type Item = Result<SAMRecord>;
    // Equivalence: EQH-BOXED-RECORDS
    fn next(&mut self) -> Option<Self::Item> {
        if self.checker.is_none() {
            return self.inner.next();
        }
        let item = self.inner.next()?;
        if let Ok(record) = &item {
            if let Err(error) = self.validate(record) {
                return Some(Err(error));
            }
        }
        Some(item)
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
    let name = record.tryGetReadName()?;
    for result in it {
        let next = result?;
        if !next.getReadPairedFlag() {
            if next.tryGetReadName()? == name {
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
        if next.tryGetReadName()? == name {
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
