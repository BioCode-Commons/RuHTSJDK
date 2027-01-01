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

//! Factory for local SAM, gzip/BGZF SAM, BAM and CRAM readers and htsget BAM.
//!
//! File and path inputs are classified by content. Explicit seekable and
//! URL inputs follow HTSJDK's source-name rules. The factory consumes its
//! input resource and the returned reader owns the corresponding streams.
//! htsget uses a configurable HTTP transport. Other URL resources use
//! the installed SeekableStreamFactory for both data and index streams.
//! Async BAM supports files, built-in URL streams and explicit owned streams.
//! Borrowed BAM data must use synchronous reading. An index may still
//! borrow its source in either mode. SAM text and CRAM remain synchronous.
#![allow(non_snake_case)]

use super::{
    cram::{
        io::{CRAMByteReader, InputStreamUtils},
        r#ref::{CRAMReferenceSource, ReferenceSource},
    },
    cram_iterator::{Reference, SharedReference},
    seekablestream::{SeekableBufferedStream, SeekableStream},
    util::{
        zip::InflaterFactory, BlockCompressedInputStream, BlockCompressedStreamConstants as Bgzf,
        BlockGunzipper, HttpTransport, NativeHttpTransport,
    },
    BAMFileReader, BAMFileReaderError, BAMFileSpan, BAMIndex, BAMReaderIndex, CRAMFileReader,
    DefaultSAMRecordFactory, Defaults, HtsgetBAMFileReader, InputResource, InputResourceType,
    QueryInterval, ReaderImplementation, SAMFileHeader, SAMRecordFactory, SAMTextReader, SamFiles,
    SamInputResource, SamReadIterator, SamReader, SamReaderError, SamReaderIndexing, SamReaderType,
    SamStreams, ValidationStringency,
};
use std::{
    cell::OnceCell,
    fmt,
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek},
    path::Path,
    sync::{Arc, LazyLock, RwLock},
};

type Result<T> = std::result::Result<T, SamReaderFactoryError>;
type ReadResult<T> = std::result::Result<T, SamReaderError>;
type RecordFactory = Arc<dyn SAMRecordFactory + Send + Sync>;

#[derive(Debug)]
pub enum SamReaderFactoryError {
    Reader(SamReaderError),
    Runtime(&'static str),
}
impl SamReaderFactoryError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Reader(e) => e.className(),
            Self::Runtime(_) => "java.lang.RuntimeException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Reader(e) => e.getMessage(),
            Self::Runtime(message) => Some((*message).to_owned()),
        }
    }
    fn unsupported(message: &'static str) -> Self {
        Self::Reader(SamReaderError::Unsupported(Some(message)))
    }
}
impl fmt::Display for SamReaderFactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reader(e) => fmt::Display::fmt(e, f),
            Self::Runtime(message) => f.write_str(message),
        }
    }
}
impl std::error::Error for SamReaderFactoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Reader(e) => Some(e),
            Self::Runtime(_) => None,
        }
    }
}
impl From<SamReaderError> for SamReaderFactoryError {
    fn from(e: SamReaderError) -> Self {
        Self::Reader(e)
    }
}
impl From<BAMFileReaderError> for SamReaderFactoryError {
    fn from(e: BAMFileReaderError) -> Self {
        Self::Reader(e.into())
    }
}
impl From<io::Error> for SamReaderFactoryError {
    fn from(e: io::Error) -> Self {
        Self::Reader(e.into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[allow(non_camel_case_types)] // Preserve the names exposed by HTSJDK.
pub enum SamReaderFactoryOption {
    INCLUDE_SOURCE_IN_RECORDS,
    CACHE_FILE_BASED_INDEXES,
    DONT_MEMORY_MAP_INDEX,
    EAGERLY_DECODE,
    VALIDATE_CRC_CHECKSUMS,
}
impl SamReaderFactoryOption {
    pub const DEFAULTS: [Self; 0] = [];
    pub const fn values() -> [Self; 5] {
        [
            Self::INCLUDE_SOURCE_IN_RECORDS,
            Self::CACHE_FILE_BASED_INDEXES,
            Self::DONT_MEMORY_MAP_INDEX,
            Self::EAGERLY_DECODE,
            Self::VALIDATE_CRC_CHECKSUMS,
        ]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::INCLUDE_SOURCE_IN_RECORDS => "INCLUDE_SOURCE_IN_RECORDS",
            Self::CACHE_FILE_BASED_INDEXES => "CACHE_FILE_BASED_INDEXES",
            Self::DONT_MEMORY_MAP_INDEX => "DONT_MEMORY_MAP_INDEX",
            Self::EAGERLY_DECODE => "EAGERLY_DECODE",
            Self::VALIDATE_CRC_CHECKSUMS => "VALIDATE_CRC_CHECKSUMS",
        }
    }
    pub fn valueOf(name: &str) -> std::result::Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|v| v.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.samtools.SamReaderFactory.Option.{name}")
            })
    }
    fn applyTo(self, reader: &mut FactorySamReader<'_>) -> Result<()> {
        if self == Self::INCLUDE_SOURCE_IN_RECORDS {
            let id = reader.identity.clone();
            reader.inner_mut().enableFileSource(Some(id), true);
        } else if let Reader::Bam(input) = &mut reader.input {
            match self {
                Self::CACHE_FILE_BASED_INDEXES => input.enableIndexCaching(true)?,
                Self::DONT_MEMORY_MAP_INDEX => input.enableIndexMemoryMapping(false)?,
                Self::EAGERLY_DECODE => input.setEagerDecode(true),
                Self::VALIDATE_CRC_CHECKSUMS => input.enableCrcChecking(true),
                Self::INCLUDE_SOURCE_IN_RECORDS => unreachable!(),
            }
        } else if let Reader::Htsget(input) = &mut reader.input {
            match self {
                Self::EAGERLY_DECODE => input.setEagerDecode(true),
                Self::VALIDATE_CRC_CHECKSUMS => input.enableCrcChecking(true),
                _ => {}
            }
        } else if let Reader::Cram(input) = &mut reader.input {
            match self {
                Self::CACHE_FILE_BASED_INDEXES => input.enableIndexCaching(true),
                Self::DONT_MEMORY_MAP_INDEX => input.enableIndexMemoryMapping(false),
                Self::EAGERLY_DECODE | Self::VALIDATE_CRC_CHECKSUMS => (),
                Self::INCLUDE_SOURCE_IN_RECORDS => unreachable!(),
            }
        }
        Ok(())
    }
}
impl fmt::Display for SamReaderFactoryOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

enum Reader<'a> {
    Text(Box<SAMTextReader<'a>>),
    Bam(Box<BAMFileReader<'a>>),
    Cram(Box<CRAMFileReader<'a>>),
    Htsget(Box<HtsgetBAMFileReader>),
}

/// Common reader returned for all formats. Record provenance uses the
/// reader's unique shared description handle to avoid a reference cycle.
pub struct FactorySamReader<'a> {
    input: Reader<'a>,
    identity: Arc<String>,
}

/// Only for read-only length consumers. GroupedMatch certifies a mapped
/// alignment wholly on the reference, one positive M covering the full
/// sequence, an equal number of qualities, and a present string RG tag.
/// Full retains all normal lazy accessors and their original diagnostics.
#[doc(hidden)]
#[allow(clippy::large_enum_variant)]
pub enum ReadLengthInput {
    Full(super::SAMRecord),
    GroupedMatch {
        reference_index: i32,
        start: i32,
        length: i32,
    },
}

/// Read-only projection after BAM record, coordinate, CIGAR, scalar tag
/// and quality checks. SingleMatch has one positive M with optional end
/// soft clips. Its length includes the clips. The grouped flag reports
/// the presence of a string RG field independently of the header.
#[doc(hidden)]
pub enum ReadLengthProjection {
    Full(super::SAMRecord),
    SingleMatch {
        reference_index: i32,
        start: i32,
        length: i32,
        grouped: bool,
    },
}

impl<'a> FactorySamReader<'a> {
    /// Consume a single unbounded read-only pass. Ok(false) leaves the
    /// original reader untouched. Use a visitor so fallback records need
    /// no additional allocation and the caller can fail at the same row.
    #[doc(hidden)]
    pub fn try_read_lengths<E>(
        &mut self,
        mut visit: impl FnMut(ReadLengthInput) -> std::result::Result<(), E>,
        map_error: impl Fn(SamReaderError) -> E,
    ) -> std::result::Result<bool, E> {
        self.scan_length_projection(false, |row| match row {
            ReadLengthProjection::Full(record) => visit(ReadLengthInput::Full(record)),
            ReadLengthProjection::SingleMatch { reference_index, start, length, grouped } => {
                debug_assert!(grouped);
                visit(ReadLengthInput::GroupedMatch { reference_index, start, length })
            }
        }, map_error)
    }

    /// The caller distinguishes a checked absent RG from a valid group.
    /// Invalid or ambiguous fields continue through the normal decoder.
    #[doc(hidden)]
    pub fn try_length_projection<E>(
        &mut self,
        visit: impl FnMut(ReadLengthProjection) -> std::result::Result<(), E>,
        map_error: impl Fn(SamReaderError) -> E,
    ) -> std::result::Result<bool, E> {
        self.scan_length_projection(true, visit, map_error)
    }

    fn scan_length_projection<E>(
        &mut self,
        classify_missing: bool,
        mut visit: impl FnMut(ReadLengthProjection) -> std::result::Result<(), E>,
        map_error: impl Fn(SamReaderError) -> E,
    ) -> std::result::Result<bool, E> {
        let Reader::Bam(reader) = &mut self.input else {
            return Ok(false);
        };
        if !reader.can_scan_lengths() {
            return Ok(false);
        }
        let read_error = |e: BAMFileReaderError| map_error(e.into());
        let mut input = reader.getIterator().map_err(&read_error)?;
        let mut pending = None;
        while pending.is_some() || input.hasNext().map_err(&read_error)? {
            if let Some((reference_index, start, length, grouped)) = pending.take() {
                pending = input.advance_after_read_length(classify_missing).map_err(&read_error)?;
                visit(ReadLengthProjection::SingleMatch {
                    reference_index,
                    start,
                    length,
                    grouped,
                })?;
            } else if let Some(row) = input
                .advance_read_length(&mut pending, classify_missing)
                .map_err(&read_error)?
            {
                let record = row
                    .intoReaderRecord()
                    .map_err(BAMFileReaderError::from)
                    .map_err(&read_error)?;
                visit(ReadLengthProjection::Full(record))?;
            }
        }
        Ok(true)
    }

    /// Consume an unfiltered SAM text input in file order. The resulting
    /// strings use the spelling of getSAMString and have no line ending.
    /// A non-text input, custom record factory or source callback returns
    /// None without requesting the iterator or advancing the reader.
    #[doc(hidden)]
    pub fn try_text_sam_lines(
        &mut self,
    ) -> ReadResult<Option<Box<dyn Iterator<Item = ReadResult<String>> + '_>>> {
        let Reader::Text(reader) = &mut self.input else {
            return Ok(None);
        };
        if !reader.can_render_lines() {
            return Ok(None);
        }
        let mut records = reader.getIterator()?;
        Ok(Some(Box::new(std::iter::from_fn(move || {
            records.hasNext().then(|| records.next_rendered())
        }))))
    }

    fn inner(&self) -> &dyn ReaderImplementation<'a> {
        match &self.input {
            Reader::Text(r) => r.as_ref(),
            Reader::Bam(r) => r.as_ref(),
            Reader::Cram(r) => r.as_ref(),
            Reader::Htsget(r) => r.as_ref(),
        }
    }
    fn inner_mut(&mut self) -> &mut dyn ReaderImplementation<'a> {
        match &mut self.input {
            Reader::Text(r) => r.as_mut(),
            Reader::Bam(r) => r.as_mut(),
            Reader::Cram(r) => r.as_mut(),
            Reader::Htsget(r) => r.as_mut(),
        }
    }
    pub fn underlyingReader(&mut self) -> &mut dyn ReaderImplementation<'a> {
        self.inner_mut()
    }
    /// For one final read-only traversal of a local BAM. The caller must not
    /// share, clone, mutate or retain records beyond this pass. In particular,
    /// array sharing on shallow clone depends on when attributes were decoded.
    /// The opt-in is local to the returned iterator and never affects queries.
    #[doc(hidden)]
    pub fn final_bam_tag_iterator(&mut self) -> ReadResult<SamReadIterator<'_>> {
        if !matches!(&self.input, Reader::Bam(_)) {
            return self.iterator();
        }
        let Reader::Bam(input) = &mut self.input else {
            unreachable!()
        };
        Ok(SamReadIterator::from_bam(input.full_iterator(true)?))
    }
    /// For a private coordinate sort into BAM. Consume each record once,
    /// without observer callbacks or attribute edits. The sorter may retain
    /// records until it closes, but must not expose them to other callers.
    #[doc(hidden)]
    pub fn coordinate_sort_iterator(&mut self) -> ReadResult<SamReadIterator<'_>> {
        if !matches!(&self.input, Reader::Bam(_)) {
            return self.iterator();
        }
        let Reader::Bam(input) = &mut self.input else {
            unreachable!()
        };
        Ok(SamReadIterator::from_bam(input.coordinate_sort_iterator()?))
    }
    /// Single-pass BAM indexing. Lazy BAM input with file sources may
    /// bypass materialization for simple rows. Non-silent readers require
    /// factory opt-in and a complete proof of validity. Other inputs use
    /// the ordinary iterator, preserving errors and missing offsets.
    pub fn index_records(
        &mut self,
    ) -> ReadResult<Box<dyn Iterator<Item = ReadResult<super::BAMIndexInput>> + '_>> {
        if !matches!(&self.input, Reader::Bam(_)) {
            return Ok(Box::new(
                self.iterator()?.map(|r| r.map(super::BAMIndexInput::full)),
            ));
        }
        let Reader::Bam(input) = &mut self.input else {
            unreachable!()
        };
        Ok(Box::new(
            input
                .getIterator()?
                .index_records()
                .map(|r| r.map_err(Into::into)),
        ))
    }
    /// For a single-use local BAM scan with the default record factory.
    /// The reader may read ahead. Close and discard it after this scan.
    pub fn prepare_sequential_bam_scan(&mut self, workers: usize) {
        if let Reader::Bam(input) = &mut self.input {
            input.text_inflate = false;
            input.decode_workers = workers.min(31);
        }
    }
    /// Single-pass local input only. Overlap BGZF decompression, keeping
    /// eager decoding, record ownership and validation on the caller thread.
    pub fn prepare_bam_inflate_ahead(&mut self, workers: usize) {
        if let Reader::Bam(input) = &mut self.input {
            input.text_inflate = false;
            input.inflate_workers = workers.min(4);
        }
    }
    /// Use only for a private, read-only pass over a local BAM. The
    /// validated lazy representation can retain the original variable bytes.
    pub fn prepare_packed_bam_scan(&mut self, workers: usize) {
        if let Reader::Bam(input) = &mut self.input {
            input.text_inflate = false;
            input.packed_serial_scan = true;
            input.inflate_workers = workers.min(4);
            input.decode_workers = 0;
        }
    }
    /// Only for a new single-use local reader. Consume one full text pass
    /// and discard the reader, including when output or validation fails.
    #[doc(hidden)]
    pub fn prepare_bam_text_scan(&mut self, workers: usize) {
        self.prepare_ordered_bam_scan(workers);
    }

    /// A private local pass that retains validation and one-record lookahead
    /// on the caller thread. Only independent BGZF members are read ahead.
    #[doc(hidden)]
    pub fn prepare_ordered_bam_scan(&mut self, workers: usize) {
        self.prepare_packed_bam_scan(workers);
        if let Reader::Bam(input) = &mut self.input {
            input.text_inflate = workers > 0;
        }
    }
    /// Let a private read-only indexed BAM traversal retain validated
    /// scalar tags until needed. Never change query bounds or read-ahead.
    pub fn prepare_packed_bam_queries(&mut self) {
        if let Reader::Bam(input) = &mut self.input {
            input.text_inflate = false;
            input.packed_interval_queries = true;
        }
    }
    pub fn isAsynchronous(&self) -> bool {
        match &self.input {
            Reader::Bam(input) => input.isAsynchronous(),
            Reader::Htsget(input) => input.isAsynchronous(),
            Reader::Text(_) | Reader::Cram(_) => false,
        }
    }
    // A beta decoder retains the initial header across close and iterator changes.
    pub(crate) fn retainedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        self.inner().getSharedFileHeader()
    }
    pub fn readerIdentity(&self) -> &Arc<String> {
        &self.identity
    }
}
impl<'a> SamReaderIndexing<'a> for FactorySamReader<'a> {
    fn getIndex(&mut self) -> ReadResult<&mut (dyn BAMIndex + 'a)> {
        self.inner_mut().getIndex()
    }
    fn hasBrowseableIndex(&mut self) -> ReadResult<bool> {
        self.inner_mut().hasBrowseableIndex()
    }
    fn getBrowseableIndex(&mut self) -> ReadResult<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        self.inner_mut().getBrowseableIndex()
    }
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> ReadResult<SamReadIterator<'_>> {
        self.inner_mut().getIteratorForSpan(span)
    }
    fn getFilePointerSpanningReads(&self) -> ReadResult<BAMFileSpan> {
        self.inner().getFilePointerSpanningReads()
    }
}
impl<'a> SamReader<'a> for FactorySamReader<'a> {
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.inner().getFileHeader()
    }
    fn getSharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        self.retainedFileHeader()
    }
    fn r#type(&mut self) -> ReadResult<SamReaderType> {
        self.inner_mut().r#type()
    }
    fn getResourceDescription(&self) -> &str {
        &self.identity
    }
    fn hasIndex(&self) -> bool {
        self.inner().hasIndex()
    }
    fn isQueryable(&self) -> bool {
        self.inner().isQueryable()
    }
    fn indexing(&mut self) -> &mut dyn SamReaderIndexing<'a> {
        self
    }
    fn iterator(&mut self) -> ReadResult<SamReadIterator<'_>> {
        self.inner_mut().getIterator()
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> ReadResult<SamReadIterator<'_>> {
        self.inner_mut().query(intervals, contained)
    }
    fn queryUnmapped(&mut self) -> ReadResult<SamReadIterator<'_>> {
        self.inner_mut().queryUnmapped()
    }
    fn queryAlignmentStart(
        &mut self,
        sequence: &str,
        start: i32,
    ) -> ReadResult<SamReadIterator<'_>> {
        self.inner_mut().queryAlignmentStart(sequence, start)
    }
    fn close(&mut self) -> ReadResult<()> {
        self.inner_mut().close()
    }
}

// The Java DEFAULT factory captures both settings at class initialization.
// Subsequent changes to BlockGunzipper only affect make() until the next
// setDefaultValidationStringency call rebuilds that factory.
static READER_DEFAULTS: LazyLock<RwLock<(ValidationStringency, InflaterFactory)>> =
    LazyLock::new(|| {
        RwLock::new((
            ValidationStringency::DEFAULT_STRINGENCY,
            BlockGunzipper::getDefaultInflaterFactory(),
        ))
    });

pub struct SamReaderFactory {
    options: [bool; 5],
    policy: ValidationStringency,
    asynchronous: bool,
    records: RecordFactory,
    builtin_text_records: bool,
    inflater: InflaterFactory,
    htsget_transport: Arc<dyn HttpTransport>,
    reference: OnceCell<SharedReference>,
}
impl Default for SamReaderFactory {
    fn default() -> Self {
        Self::makeDefault()
    }
}
impl SamReaderFactory {
    pub fn make() -> Self {
        LazyLock::force(&READER_DEFAULTS);
        Self::with_settings(
            ValidationStringency::DEFAULT_STRINGENCY,
            BlockGunzipper::getDefaultInflaterFactory(),
        )
    }
    fn with_settings(policy: ValidationStringency, inflater: InflaterFactory) -> Self {
        Self {
            options: [false; 5],
            policy,
            asynchronous: Defaults::USE_ASYNC_IO_READ_FOR_SAMTOOLS,
            records: Arc::new(DefaultSAMRecordFactory::new()),
            builtin_text_records: true,
            inflater,
            htsget_transport: Arc::new(NativeHttpTransport),
            reference: OnceCell::new(),
        }
    }
    pub fn makeDefault() -> Self {
        let (policy, inflater) = *READER_DEFAULTS.read().unwrap_or_else(|e| e.into_inner());
        Self::with_settings(policy, inflater)
    }
    /// Capture the current inflater and policy for future makeDefault calls.
    pub fn setDefaultValidationStringency(policy: ValidationStringency) {
        *READER_DEFAULTS.write().unwrap_or_else(|e| e.into_inner()) =
            (policy, BlockGunzipper::getDefaultInflaterFactory());
    }
    pub fn validationStringency(&self) -> ValidationStringency {
        self.policy
    }
    pub fn setValidationStringency(&mut self, policy: ValidationStringency) -> &mut Self {
        self.policy = policy;
        self
    }
    pub fn samRecordFactory(&mut self, factory: RecordFactory) -> &mut Self {
        self.records = factory;
        self.builtin_text_records = false;
        self
    }
    pub fn inflaterFactory(&mut self, factory: InflaterFactory) -> &mut Self {
        self.inflater = factory;
        self
    }
    /// Use this transport for both htsget tickets and their data blocks.
    pub fn htsgetTransport(&mut self, transport: Arc<dyn HttpTransport>) -> &mut Self {
        self.htsget_transport = transport;
        self
    }
    /// Apply to subsequently opened BAM readers. Stream inputs must use
    /// SamInputResource::ofOwnedInputStream or ofOwnedSeekableStream when
    /// asynchronous input is enabled.
    pub fn setUseAsyncIo(&mut self, asynchronous: bool) -> &mut Self {
        self.asynchronous = asynchronous;
        self
    }
    pub fn referenceSource(&self) -> Option<&dyn CRAMReferenceSource> {
        self.reference.get().map(|r| r as &dyn CRAMReferenceSource)
    }
    pub fn referenceSequence(&mut self, path: impl AsRef<Path>) -> Result<&mut Self> {
        self.referenceSequenceNullable(Some(path.as_ref()))
    }
    /// Opt in for a private read-only reference. Custom reference sources
    /// and readers with externally shared buffers retain their original path.
    #[doc(hidden)]
    pub fn localReferenceRegions(&mut self, path: &Path) -> Result<&mut Self> {
        let source = ReferenceSource::local_regions(path).map_err(SamReaderError::from)?;
        Ok(self.setReferenceSource(Some(Box::new(source))))
    }
    pub fn referenceSequenceNullable(&mut self, path: Option<&Path>) -> Result<&mut Self> {
        let source = ReferenceSource::fromOptionalPath(path).map_err(SamReaderError::from)?;
        Ok(self.setReferenceSource(Some(Box::new(source))))
    }
    pub fn setReferenceSource(
        &mut self,
        reference: Option<Box<dyn CRAMReferenceSource>>,
    ) -> &mut Self {
        self.reference =
            reference.map_or_else(OnceCell::new, |r| OnceCell::from(SharedReference::new(r)));
        self
    }
    fn cram_reference<'a>(&self) -> Reference<'a> {
        // Install the lazy default only after identifying the first CRAM.
        // A subsequent reader shares its cache but owns its own cursor.
        let shared = self
            .reference
            .get_or_init(|| SharedReference::new(ReferenceSource::getDefaultCRAMReferenceSource()));
        Reference::Owned(shared.clone())
    }
    pub fn enable(
        &mut self,
        options: impl IntoIterator<Item = SamReaderFactoryOption>,
    ) -> &mut Self {
        for option in options {
            self.setOption(option, true);
        }
        self
    }
    pub fn disable(
        &mut self,
        options: impl IntoIterator<Item = SamReaderFactoryOption>,
    ) -> &mut Self {
        for option in options {
            self.setOption(option, false);
        }
        self
    }
    pub fn setOption(&mut self, option: SamReaderFactoryOption, enabled: bool) -> &mut Self {
        self.options[option as usize] = enabled;
        self
    }
    /// Reapply enabled options in declaration order. Disabling an option
    /// affects subsequently opened readers and does not undo a prior apply.
    pub fn reapplyOptions(&self, reader: &mut FactorySamReader<'_>) -> Result<()> {
        for option in SamReaderFactoryOption::values() {
            if self.options[option as usize] {
                option.applyTo(reader)?;
            }
        }
        Ok(())
    }
    /// File overload. The index is attached before format detection.
    pub fn open(&self, file: impl AsRef<Path>) -> Result<FactorySamReader<'static>> {
        let file = file.as_ref();
        let mut resource = SamInputResource::ofFile(file);
        if let Some(index) = SamFiles::findIndex(file) {
            resource.indexFile(index);
        }
        self.openResource(resource)
    }
    pub fn openPath(&self, path: impl AsRef<Path>) -> Result<FactorySamReader<'static>> {
        let path = path.as_ref();
        let mut resource = SamInputResource::ofPath(path);
        if let Some(index) = SamFiles::findIndex(path) {
            resource.indexPath(index);
        }
        self.openResource(resource)
    }
    /// Use the caller's resolved local index and validation setting for one open.
    /// A cleared setting reaches the format's reader without altering the factory.
    pub fn openLocalPathWithValidationStringency(
        &self,
        path: impl AsRef<Path>,
        index: Option<&Path>,
        policy: Option<ValidationStringency>,
    ) -> Result<FactorySamReader<'static>> {
        let mut resource = SamInputResource::ofPath(path.as_ref());
        if let Some(index) = index {
            resource.indexPath(index);
        }
        self.openResourceWithPolicy(resource, policy)
    }
    pub fn openWithWrappers<'a, C, I>(
        &self,
        path: impl AsRef<Path>,
        data_wrapper: Option<impl Fn(File) -> io::Result<C> + 'a>,
        index_wrapper: Option<impl Fn(File) -> io::Result<I> + 'a>,
    ) -> Result<FactorySamReader<'a>>
    where
        C: Read + Seek + Send + 'static,
        I: Read + Seek + Send + 'static,
    {
        let path = path.as_ref();
        let mut resource = match data_wrapper {
            Some(wrapper) => SamInputResource::ofPathWithWrapper(path, wrapper),
            None => SamInputResource::ofPath(path),
        };
        if let Some(index) = SamFiles::findIndex(path) {
            match index_wrapper {
                Some(wrapper) => resource.indexPathWithWrapper(index, wrapper),
                None => resource.indexPath(index),
            };
        }
        self.openResource(resource)
    }
    pub fn openResource<'a>(&self, resource: SamInputResource<'a>) -> Result<FactorySamReader<'a>> {
        self.openResourceWithPolicy(resource, Some(self.policy))
    }
    fn openResourceWithPolicy<'a>(
        &self,
        resource: SamInputResource<'a>,
        policy: Option<ValidationStringency>,
    ) -> Result<FactorySamReader<'a>> {
        let identity = Arc::new(resource.to_string());
        let (data, index) = resource.intoParts();
        let input = match data.r#type() {
            InputResourceType::HTSGET => {
                Reader::Htsget(Box::new(HtsgetBAMFileReader::fromHtsgetURIWithTransport(
                    data.asHtsgetURI().expect("htsget resource"),
                    false,
                    self.policy,
                    self.records.clone(),
                    self.asynchronous,
                    self.inflater,
                    self.htsget_transport.clone(),
                )?))
            }
            InputResourceType::SEEKABLE_STREAM | InputResourceType::URL => {
                self.named(data, index)?
            }
            _ => self.detect(data, index, policy)?,
        };
        let mut reader = FactorySamReader { input, identity };
        self.reapplyOptions(&mut reader)?;
        Ok(reader)
    }
    fn named<'a>(
        &self,
        mut data: InputResource<'a>,
        index: Option<InputResource<'a>>,
    ) -> Result<Reader<'a>> {
        let source = data
            .asUnbufferedSeekableStream()?
            .ok_or_else(|| SamReaderFactoryError::unsupported("A seekable stream is required"))?;
        let bam = SamStreams::sourceLikeBam(source);
        let cram = !bam && SamStreams::sourceLikeCram(source);
        if !bam && !cram {
            return self.text(data, Some(self.policy));
        }
        let reference = cram.then(|| self.cram_reference());
        let index_defined = index.is_some();
        let index = index
            .map(InputResource::intoSeekable)
            .transpose()?
            .flatten()
            .map(|stream| SeekableBufferedStream::withBufferSize(stream, Defaults::BUFFER_SIZE))
            .transpose()?;
        if let Some(reference) = reference {
            let stream = data.intoSeekable()?.ok_or_else(|| {
                SamReaderFactoryError::unsupported("A seekable stream is required")
            })?;
            let stream = SeekableBufferedStream::withBufferSize(stream, Defaults::BUFFER_SIZE)?;
            let missing_stream = index_defined && index.is_none() && Defaults::BUFFER_SIZE > 0;
            let index = index.map(|i| Box::new(i) as Box<dyn SeekableStream + 'a>);
            let mut reader =
                CRAMFileReader::shared_seekable(stream, index, reference, self.policy)?;
            reader.getIterator()?.mark_buffered_seekable();
            // HTSJDK wraps even a null seekable index in a buffered stream
            // for CRAM. Its first read fails after the data header is read.
            if missing_stream {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "java.io.IOException: Stream closed",
                )
                .into());
            }
            return Ok(Reader::Cram(Box::new(reader)));
        }
        let reader = if self.asynchronous {
            let stream = data.intoOwnedSeekable().map_err(|_| {
                SamReaderFactoryError::unsupported(
                    "Asynchronous BAM input requires ofOwnedSeekableStream",
                )
            })?;
            let stream = SeekableBufferedStream::withBufferSize(stream, Defaults::BUFFER_SIZE)?;
            if let Some(index) = index {
                BAMFileReader::fromSeekableWithIndexAndAsyncIo(
                    stream,
                    index,
                    false,
                    true,
                    self.policy,
                    self.records.clone(),
                    self.inflater,
                )?
            } else {
                BAMFileReader::fromSeekableWithAsyncIo(
                    stream,
                    None,
                    false,
                    true,
                    self.policy,
                    self.records.clone(),
                    self.inflater,
                )?
            }
        } else {
            let stream = data.intoSeekable()?.ok_or_else(|| {
                SamReaderFactoryError::unsupported("A seekable stream is required")
            })?;
            let stream = SeekableBufferedStream::withBufferSize(stream, Defaults::BUFFER_SIZE)?;
            if let Some(index) = index {
                BAMFileReader::fromSeekableWithIndex(
                    stream,
                    index,
                    false,
                    self.policy,
                    self.records.clone(),
                    self.inflater,
                )?
            } else {
                BAMFileReader::fromSeekable(
                    stream,
                    None,
                    false,
                    self.policy,
                    self.records.clone(),
                    self.inflater,
                )?
            }
        };
        Ok(Reader::Bam(Box::new(reader)))
    }
    fn text<'a>(
        &self,
        input: impl Read + 'a,
        policy: Option<ValidationStringency>,
    ) -> Result<Reader<'a>> {
        let reader = SAMTextReader::new(input, policy, self.records.clone())?;
        Ok(self.text_reader(reader))
    }

    fn text_reader<'a>(&self, mut reader: SAMTextReader<'a>) -> Reader<'a> {
        if self.builtin_text_records {
            reader.use_builtin_text_records();
        }
        Reader::Text(Box::new(reader))
    }
    fn detect<'a>(
        &self,
        mut data: InputResource<'a>,
        index: Option<InputResource<'a>>,
        policy: Option<ValidationStringency>,
    ) -> Result<Reader<'a>> {
        let file = data.asFile().map(Path::to_owned);
        let index_file = index.as_ref().and_then(InputResource::asFile);
        let (format, prefix) = detect_prefix(&mut data)?;
        if matches!(format, Format::Bam) {
            let reader = if let Some(path) = file.filter(|p| p.is_file()) {
                // The original local-file constructor reopens the file
                // after the initial inspection, even with path wrappers.
                drop(data);
                BAMFileReader::withAsyncOptions(
                    path,
                    index_file,
                    false,
                    self.asynchronous,
                    policy,
                    self.records.clone(),
                    self.inflater,
                )?
            } else if self.asynchronous {
                let stream = data.intoOwnedInput().map_err(|_| {
                    SamReaderFactoryError::unsupported(
                        "Asynchronous BAM input requires ofOwnedInputStream",
                    )
                })?;
                BAMFileReader::fromInputStreamWithAsyncIo(
                    Cursor::new(prefix).chain(stream),
                    index_file,
                    false,
                    true,
                    policy,
                    self.records.clone(),
                    self.inflater,
                )?
            } else {
                BAMFileReader::fromInputStream(
                    Cursor::new(prefix).chain(data),
                    index_file,
                    false,
                    policy,
                    self.records.clone(),
                    self.inflater,
                )?
            };
            return Ok(Reader::Bam(Box::new(reader)));
        }
        if matches!(format, Format::Cram) {
            let reference = self.cram_reference();
            let reader = if let Some(path) = file.filter(|p| p.is_file()) {
                drop(data);
                CRAMFileReader::open(&path, index_file, reference, policy)?
            } else {
                // The stream overload with a non-seekable data source uses
                // only a file index. Replay all bytes consumed by detection.
                let index = CRAMFileReader::open_index_stream(index_file)?;
                let input = InputStreamUtils::fromReader(Cursor::new(prefix).chain(data));
                let mut reader = CRAMFileReader::create(input, reference, policy, index)?;
                reader.getIterator()?.mark_buffered_input();
                reader
            };
            return Ok(Reader::Cram(Box::new(reader)));
        }
        let input = Cursor::new(prefix).chain(data);
        match format {
            Format::Bam | Format::Cram => unreachable!(),
            Format::Bgzf => self.text(
                BlockCompressedInputStream::new(input).into_text_reader(),
                policy,
            ),
            Format::Gzip => self.text(SamGzip::new(input)?, policy),
            Format::Text => {
                if index.is_some() {
                    return Err(SamReaderFactoryError::Runtime(
                        "Cannot use index file with textual SAM file",
                    ));
                }
                if let Some(path) = file {
                    Ok(self.text_reader(SAMTextReader::withFile(
                        input,
                        path,
                        policy,
                        self.records.clone(),
                    )?))
                } else {
                    self.text(input, policy)
                }
            }
        }
    }
    pub fn getFileHeader(&self, file: impl AsRef<Path>) -> Result<SAMFileHeader> {
        copy_header(self.open(file)?)
    }
    pub fn getFileHeaderPath(&self, path: impl AsRef<Path>) -> Result<SAMFileHeader> {
        copy_header(self.openPath(path)?)
    }
}

// Java checks the entire previous member before probing for a following
// header. A failed probe ends the stream. Errors in a body or trailer never
// go through this branch, even for the last member. This gzip SAM reader
// is independent of BGZF framing and its virtual offsets.
struct SamGzip<R: Read> {
    body: flate2::CrcReader<flate2::bufread::DeflateDecoder<std::io::BufReader<R>>>,
    finished: bool,
}

impl<R: Read> SamGzip<R> {
    fn new(input: R) -> std::io::Result<Self> {
        // Keep compressed read-ahead bounded while feeding a larger input slice.
        let mut source = std::io::BufReader::with_capacity(64 * 1024, input);
        Self::header(&mut source)?;
        Ok(Self {
            body: flate2::CrcReader::new(flate2::bufread::DeflateDecoder::new(source)),
            finished: false,
        })
    }

    fn header(source: &mut impl std::io::BufRead) -> std::io::Result<()> {
        use std::io::{BufRead, Error, ErrorKind};
        let mut header = flate2::CrcReader::new(source);
        // Stop as soon as a probe fails. Waiting for all ten bytes can
        // block on a stream even after a non-gzip signature is known.
        let mut magic = [0; 2];
        header.read_exact(&mut magic)?;
        if magic != [31, 139] {
            return Err(Error::new(ErrorKind::InvalidData, "Invalid GZIP header"));
        }
        let mut byte = [0; 1];
        header.read_exact(&mut byte)?;
        if byte[0] != 8 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Unsupported compression method",
            ));
        }
        header.read_exact(&mut byte)?;
        let flags = byte[0];
        header.read_exact(&mut [0; 6])?;
        if flags & 4 != 0 {
            let mut length = [0; 2];
            header.read_exact(&mut length)?;
            let mut remaining = usize::from(u16::from_le_bytes(length));
            while remaining > 0 {
                let n = header.fill_buf()?.len().min(remaining);
                if n == 0 {
                    return Err(ErrorKind::UnexpectedEof.into());
                }
                header.consume(n);
                remaining -= n;
            }
        }
        // The name and comment are NUL-terminated. Like GZIPInputStream
        // discard both incrementally and include them in the header CRC.
        for flag in [8, 16] {
            if flags & flag == 0 {
                continue;
            }
            loop {
                let bytes = header.fill_buf()?;
                if bytes.is_empty() {
                    return Err(ErrorKind::UnexpectedEof.into());
                }
                if let Some(end) = bytes.iter().position(|&b| b == 0) {
                    header.consume(end + 1);
                    break;
                }
                let count = bytes.len();
                header.consume(count);
            }
        }
        if flags & 2 != 0 {
            let expected = header.crc().sum() as u16;
            let mut checksum = [0; 2];
            header.read_exact(&mut checksum)?;
            if expected != u16::from_le_bytes(checksum) {
                return Err(Error::new(ErrorKind::InvalidData, "Corrupt GZIP header"));
            }
        }
        Ok(())
    }
}

impl<R: Read> Read for SamGzip<R> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Error, ErrorKind};
        if self.finished || output.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.body.read(output)?;
            if n != 0 {
                return Ok(n);
            }
            self.finished = true;
            let crc = self.body.crc().sum();
            let size = self.body.crc().amount();
            let input = self.body.get_mut().get_mut();
            // Check CRC before requesting the length, just as readTrailer
            // does on a short underlying stream.
            for expected in [crc, size] {
                let mut actual = [0; 4];
                input.read_exact(&mut actual)?;
                if u32::from_le_bytes(actual) != expected {
                    return Err(Error::new(ErrorKind::InvalidData, "Corrupt GZIP trailer"));
                }
            }
            if Self::header(input).is_err() {
                return Ok(0);
            }
            self.body.get_mut().reset_data();
            self.body.reset();
            self.finished = false;
        }
    }
}

enum Format {
    Bam,
    Bgzf,
    Gzip,
    Cram,
    Text,
}

/// Replay the inspected prefix for nonseekable input. Only a candidate
/// BGZF stream needs the full BAM detection window.
fn detect_prefix(input: &mut impl Read) -> io::Result<(Format, Vec<u8>)> {
    // The factory's initial buffered stream can read ahead beyond the
    // format detection window. Keep that data on the calling thread,
    // including for a stream wholly consumed before async dispatch.
    let mut input = BufReader::with_capacity(
        Bgzf::MAX_COMPRESSED_BLOCK_SIZE.max(Defaults::BUFFER_SIZE as usize),
        input,
    );
    let mut prefix = Vec::with_capacity(Bgzf::BLOCK_HEADER_LENGTH);
    input
        .by_ref()
        .take(Bgzf::BLOCK_HEADER_LENGTH as u64)
        .read_to_end(&mut prefix)?;
    let format = if BlockCompressedInputStream::isValidFile(&mut CRAMByteReader::new(&prefix))? {
        let length = Bgzf::MAX_COMPRESSED_BLOCK_SIZE - prefix.len();
        input
            .by_ref()
            .take(length as u64)
            .read_to_end(&mut prefix)?;
        if SamStreams::isBAMFile(&mut CRAMByteReader::new(&prefix))? {
            Format::Bam
        } else {
            Format::Bgzf
        }
    } else if prefix.starts_with(&[Bgzf::GZIP_ID1, Bgzf::GZIP_ID2]) {
        let length = 8000 - prefix.len();
        input
            .by_ref()
            .take(length as u64)
            .read_to_end(&mut prefix)?;
        if SamStreams::isGzippedSAMFile(&mut CRAMByteReader::new(&prefix))? {
            Format::Gzip
        } else {
            Format::Text
        }
    } else if SamStreams::isCRAMFile(&mut CRAMByteReader::new(&prefix))? {
        Format::Cram
    } else {
        Format::Text
    };
    // Replay both the inspected data and any unread part of the buffer.
    prefix.extend_from_slice(input.buffer());
    Ok((format, prefix))
}

/// Preserve the original VN and validation diagnostics. HTSJDK's header
/// clone serializes through a codec and can update the header version.
fn copy_header(mut reader: FactorySamReader<'_>) -> Result<SAMFileHeader> {
    let source = reader
        .getFileHeader()
        .ok_or_else(|| SamReaderError::illegal_state("File reader is closed"))?;
    let mut header = SAMFileHeader::withSequenceDictionary(source.getSequenceDictionary().clone());
    header
        .setAttribute(SAMFileHeader::VERSION_TAG, None)
        .map_err(SamReaderFactoryError::Runtime)?;
    for (key, value) in source.getAttributes() {
        header
            .setAttribute(key, Some(value))
            .map_err(SamReaderFactoryError::Runtime)?;
    }
    header.setReadGroups(source.getReadGroups().iter().cloned());
    header.setProgramRecords(source.getProgramRecords().iter().cloned());
    header.setComments(source.getComments());
    header.setValidationErrors(source.getValidationErrors().iter().cloned());
    reader.close()?;
    Ok(header)
}
