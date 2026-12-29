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
//! borrow its source in either mode. SAM text remains synchronous. Regular CRAM scans can decode slices ahead.
#![allow(non_snake_case)]

use super::{
    cram::{
        io::{CRAMByteReader, InputStreamUtils},
        r#ref::{CRAMReferenceSource, ReferenceSource},
    },
    cram_iterator::{Reference, SharedReference},
    seekablestream::{SeekableBufferedStream, SeekableStream},
    util::{
        gzip_header_length, input_warnings, zip::InflaterFactory, BlockCompressedInputStream,
        BlockCompressedStreamConstants as Bgzf, BlockGunzipper, GzipReader, HttpTransport, Log,
        NativeHttpTransport, RuntimeIOException, TextReads,
    },
    BAMFileReader, BAMFileReaderError, BAMFileSpan, BAMIndex, BAMReaderIndex, CRAMFileReader,
    DefaultSAMRecordFactory, Defaults, HtsgetBAMFileReader, InputResource, InputResourceType,
    QueryInterval, ReaderImplementation, SAMException, SAMFileHeader, SAMRecordFactory,
    SAMTextReader, SamFiles, SamInputResource, SamReadIterator, SamReader, SamReaderError,
    SamReaderIndexing, SamReaderType, SamStreams, ValidationStringency,
};
use std::{
    cell::OnceCell,
    fmt,
    fs::File,
    io::{self, BufRead, BufReader, Cursor, Read, Seek},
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
                _ => self.log_ignored(),
            }
        } else if let Reader::Cram(input) = &mut reader.input {
            match self {
                Self::CACHE_FILE_BASED_INDEXES => input.enableIndexCaching(true),
                Self::DONT_MEMORY_MAP_INDEX => input.enableIndexMemoryMapping(false),
                Self::EAGERLY_DECODE | Self::VALIDATE_CRC_CHECKSUMS => self.log_ignored(),
                Self::INCLUDE_SOURCE_IN_RECORDS => unreachable!(),
            }
        } else {
            self.log_ignored();
        }
        Ok(())
    }
    /// The class is the one of the reader that HTSJDK gives to the option.
    fn log_ignored(self) {
        Log::getInstance("Option").debug([format!(
            "Ignoring {self} option; does not apply to PrimitiveSamReaderToSamReaderAdapter readers."
        )]);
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

fn reader_of<'r, 'a>(input: &'r mut Reader<'a>) -> &'r mut dyn ReaderImplementation<'a> {
    match input {
        Reader::Text(r) => r.as_mut(),
        Reader::Bam(r) => r.as_mut(),
        Reader::Cram(r) => r.as_mut(),
        Reader::Htsget(r) => r.as_mut(),
    }
}

/// Common reader returned for all formats. Record provenance uses the
/// reader's unique shared description handle to avoid a reference cycle.
pub struct FactorySamReader<'a> {
    input: Reader<'a>,
    identity: Arc<String>,
    sparse: Option<std::path::PathBuf>,
}
impl<'a> FactorySamReader<'a> {
    fn inner(&self) -> &dyn ReaderImplementation<'a> {
        match &self.input {
            Reader::Text(r) => r.as_ref(),
            Reader::Bam(r) => r.as_ref(),
            Reader::Cram(r) => r.as_ref(),
            Reader::Htsget(r) => r.as_ref(),
        }
    }
    fn inner_mut(&mut self) -> &mut dyn ReaderImplementation<'a> {
        reader_of(&mut self.input)
    }
    /// Inspect the input format without opening or probing its index.
    pub fn is_bam(&self) -> bool {
        matches!(self.input, Reader::Bam(_))
    }
    pub fn underlyingReader(&mut self) -> &mut dyn ReaderImplementation<'a> {
        self.inner_mut()
    }
    // Equivalence: EQH-TEXT-LINES
    /// The lines of all records of a SAM text, as `getSAMString` writes them, but without the
    /// end of the line. None without reading anything if the input is no text, or if records are
    /// to be made by a factory of the caller or to know their source.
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
    // Equivalence: EQH-PACKED-VALIDATION
    /// For one last pass over a local BAM that only reads. The caller must not share, clone,
    /// change or keep a record: whether a shallow clone shares the array of a tag depends on
    /// when the tag was decoded. Other iterators of the reader do not change.
    #[doc(hidden)]
    pub fn final_bam_tag_iterator(&mut self) -> ReadResult<SamReadIterator<'_>> {
        match &mut self.input {
            Reader::Bam(input) => Ok(SamReadIterator::from_bam(input.final_iterator()?)),
            input => reader_of(input).getIterator(),
        }
    }
    // Equivalence: EQH-PACKED-VALIDATION
    /// For a private sort by coordinate into a BAM file. The sort takes each record once, edits
    /// no tag and gives no record to others. It can keep them until it closes.
    #[doc(hidden)]
    pub fn coordinate_sort_iterator(&mut self) -> ReadResult<SamReadIterator<'_>> {
        match &mut self.input {
            Reader::Bam(input) => {
                let records = input.coordinate_sort_iterator()?;
                Ok(SamReadIterator::from_bam(records))
            }
            input => reader_of(input).getIterator(),
        }
    }
    // Equivalence: EQH-INDEX-PROJECTION
    /// The records for `BAMIndexer::processInput`, with their places in the file. A BAM reader
    /// with file sources can leave out what an index does not need. Errors and missing places
    /// are those of the ordinary iterator.
    pub fn index_records(
        &mut self,
    ) -> ReadResult<Box<dyn Iterator<Item = ReadResult<super::BAMIndexInput>> + '_>> {
        Ok(match &mut self.input {
            Reader::Bam(input) => Box::new(
                input
                    .getIterator()?
                    .index_records()
                    .map(|row| row.map_err(Into::into)),
            ),
            input => Box::new(
                reader_of(input)
                    .getIterator()?
                    .map(|row| row.map(super::BAMIndexInput::full)),
            ),
        })
    }
    /// A hint for a single scan of a local BAM. Regular files are always
    /// read ahead on the shared threads, so there is nothing to prepare.
    pub fn prepare_sequential_bam_scan(&mut self, _workers: usize) {}
    /// See `prepare_sequential_bam_scan`.
    pub fn prepare_bam_inflate_ahead(&mut self, _workers: usize) {}
    /// Use only for a private, read-only pass over a local BAM. The
    /// validated lazy representation can retain the original variable bytes.
    /// The number of workers is a hint without effect.
    pub fn prepare_packed_bam_scan(&mut self, _workers: usize) {
        if let Reader::Bam(input) = &mut self.input {
            input.packed_serial_scan = true;
        }
    }
    /// The same for a single pass that writes the records as text.
    #[doc(hidden)]
    pub fn prepare_bam_text_scan(&mut self, workers: usize) {
        self.prepare_packed_bam_scan(workers);
    }
    /// The same for private, read-only queries of a local BAM.
    pub fn prepare_packed_bam_queries(&mut self) {
        if let Reader::Bam(input) = &mut self.input {
            input.packed_interval_queries = true;
        }
    }
    /// Keep checked scalar tags together during an eager sequential BAM pass.
    /// The original variable block is discarded as in ordinary eager decoding.
    pub fn prepare_eager_scalar_tags(&mut self) {
        if let Reader::Bam(input) = &mut self.input {
            input.eager_scalar_tags = true;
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
        if contained
            || intervals.len() < 64
            || intervals.iter().any(|q| q.start <= 0 || q.end < q.start)
            || self.sparse.is_none()
        {
            return self.inner_mut().query(intervals, contained);
        }
        match (self.sparse.take(), &mut self.input) {
            (Some(path), Reader::Bam(reader)) => {
                super::sparse_bam_query::overlapping(reader, path, intervals)
            }
            _ => unreachable!("only a local BAM reader can prepare a sparse query"),
        }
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

/// The stringency and the inflater of HTSJDK's default factory. It takes the inflater when the
/// class is loaded and again when the stringency is set. A new default of `BlockGunzipper`
/// counts for `make` at once, but for `makeDefault` only after that.
static READER_DEFAULTS: LazyLock<RwLock<(Option<ValidationStringency>, InflaterFactory)>> =
    LazyLock::new(|| {
        RwLock::new((
            Some(ValidationStringency::DEFAULT_STRINGENCY),
            BlockGunzipper::getDefaultInflaterFactory(),
        ))
    });

pub struct SamReaderFactory {
    options: [bool; 5],
    policy: ValidationStringency,
    /// The policy is null. The first SAM or BAM header fails.
    null_policy: bool,
    asynchronous: bool,
    records: RecordFactory,
    /// `records` is the factory of `make`.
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
        // The first call of any function loads the class.
        LazyLock::force(&READER_DEFAULTS);
        Self::with_inflater(BlockGunzipper::getDefaultInflaterFactory())
    }
    fn with_inflater(inflater: InflaterFactory) -> Self {
        Self {
            options: [false; 5],
            policy: ValidationStringency::DEFAULT_STRINGENCY,
            null_policy: false,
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
        let mut factory = Self::with_inflater(inflater);
        factory.setValidationStringency(policy);
        factory
    }
    /// Set the policy for future makeDefault calls only, with the current
    /// default inflater. HTSJDK stores a null as well.
    pub fn setDefaultValidationStringency(policy: impl Into<Option<ValidationStringency>>) {
        *READER_DEFAULTS.write().unwrap_or_else(|e| e.into_inner()) =
            (policy.into(), BlockGunzipper::getDefaultInflaterFactory());
    }
    pub fn validationStringency(&self) -> ValidationStringency {
        self.policy
    }
    /// HTSJDK takes a null, and rejects it when it reads a SAM header.
    pub fn setValidationStringency(
        &mut self,
        policy: impl Into<Option<ValidationStringency>>,
    ) -> &mut Self {
        let policy = policy.into();
        self.null_policy = policy.is_none();
        // A null is not STRICT for those who ask.
        self.policy = policy.unwrap_or(ValidationStringency::SILENT);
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
    // Equivalence: EQH-SPARSE-BAM
    /// A default reader with index caching, for a single read-only overlap query.
    /// Requires stable local files. Discard the reader after the query, without
    /// reconfiguring it or observing the position of the underlying stream.
    pub fn open_for_loci<'a>(
        resource: SamInputResource<'a>,
        reference: Option<&Path>,
    ) -> Result<FactorySamReader<'a>> {
        let mut factory = Self::makeDefault();
        factory
            .enable([SamReaderFactoryOption::CACHE_FILE_BASED_INDEXES])
            .referenceSequenceNullable(reference)?;
        let path = resource.data().asFile().map(Path::to_owned);
        let mut reader = factory.openResource(resource)?;
        if super::util::parallelism::threads() > 1
            && factory.policy != ValidationStringency::LENIENT
            && !reader.isAsynchronous()
            && matches!(reader.input, Reader::Bam(_))
            && reader.hasIndex()
        {
            reader.sparse = path.filter(|p| p.is_file());
        }
        Ok(reader)
    }
    pub fn openResource<'a>(&self, resource: SamInputResource<'a>) -> Result<FactorySamReader<'a>> {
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
            _ => self.detect(data, index)?,
        };
        let mut reader = FactorySamReader {
            input,
            identity,
            sparse: None,
        };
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
            Log::getInstance("SamReaderFactory").warn([
                "Unable to detect file format from input URL or stream, assuming SAM format.",
            ]);
            return Ok(self.text_reader(self.text(data)?));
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
            let reader = CRAMFileReader::shared_seekable(stream, index, reference, self.policy)?;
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
    fn text<'a>(&self, input: impl Read + 'a) -> Result<SAMTextReader<'a>> {
        let records = self.records.clone();
        Ok(SAMTextReader::new(input, self.policy, records)?)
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
    ) -> Result<Reader<'a>> {
        let file = data.asFile().map(Path::to_owned);
        let index_file = index.as_ref().and_then(InputResource::asFile);
        let (format, prefix) = detect_prefix(&mut data).map_err(RuntimeIOException::rethrow)?;
        if self.null_policy && !matches!(format, Format::Cram) {
            let message = "null validationStringency not allowed";
            return Err(SamReaderError::illegal_argument(message).into());
        }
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
                    self.policy,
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
                    self.policy,
                    self.records.clone(),
                    self.inflater,
                )?
            } else {
                BAMFileReader::fromInputStream(
                    Cursor::new(prefix).chain(data),
                    index_file,
                    false,
                    self.policy,
                    self.records.clone(),
                    self.inflater,
                )?
            };
            return Ok(Reader::Bam(Box::new(reader)));
        }
        if matches!(format, Format::Cram) {
            let reference = self.cram_reference();
            let name = file.as_deref().map(|p| p.display().to_string());
            let reader = if let Some(path) = file.filter(|p| p.is_file()) {
                drop(data);
                CRAMFileReader::open(&path, index_file, reference, Some(self.policy))?
            } else {
                // The stream overload with a non-seekable data source uses
                // only a file index. Replay all bytes consumed by detection.
                let index = CRAMFileReader::open_index_stream(index_file)?;
                let input = InputStreamUtils::fromReader(Cursor::new(prefix).chain(data));
                CRAMFileReader::create(input, reference, Some(self.policy), index, name)?
            };
            return Ok(Reader::Cram(Box::new(reader)));
        }
        let empty = prefix.is_empty();
        let name = file.as_deref().map(|p| p.display().to_string());
        let input = Cursor::new(prefix).chain(data);
        let reader = match format {
            Format::Bam | Format::Cram => unreachable!(),
            Format::Bgzf => {
                let input = BlockCompressedInputStream::new(input);
                self.text(TextReads::open(input, file.as_deref()))?
            }
            Format::Gzip => {
                let input = GzipReader::from_read(input, file.as_deref())?;
                self.text(input.text(Defaults::NON_ZERO_BUFFER_SIZE as usize))?
            }
            Format::Text => {
                if index.is_some() {
                    return Err(SamReaderFactoryError::Runtime(
                        "Cannot use index file with textual SAM file",
                    ));
                }
                if let Some(path) = file {
                    let records = self.records.clone();
                    SAMTextReader::withFile(input, path, self.policy, records)?
                } else {
                    self.text(input)?
                }
            }
        };
        // Whatever is no other format counts as SAM text, and SAM text needs no
        // header. Say so if this makes an empty file out of some data.
        if !empty && reader.found_nothing() {
            input_warnings::warn(
                name.as_deref().unwrap_or("The input stream"),
                "has data, but no header and no record was found. It counts as an empty SAM file.",
            );
        }
        Ok(self.text_reader(reader))
    }
    pub fn getFileHeader(&self, file: impl AsRef<Path>) -> Result<SAMFileHeader> {
        copy_header(self.open(file)?)
    }
    pub fn getFileHeaderPath(&self, path: impl AsRef<Path>) -> Result<SAMFileHeader> {
        copy_header(self.openPath(path)?)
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
        // The header can be longer than 8000 bytes. Java tests all that fits into its buffer.
        let mut format = Format::Text;
        for size in [8000, input.capacity()] {
            let length = size - prefix.len();
            input
                .by_ref()
                .take(length as u64)
                .read_to_end(&mut prefix)?;
            if SamStreams::isGzippedSAMFile(&mut CRAMByteReader::new(&prefix))? {
                format = Format::Gzip;
                break;
            }
        }
        // The inflater asks for 512 bytes at once. If they are not in the full buffer, it
        // drops its start, and HTSJDK cannot go back.
        if prefix.len() == input.capacity() && !input.fill_buf()?.is_empty() {
            let lost = match gzip_header_length(&prefix) {
                Ok(length) => prefix.len() - length < 512,
                Err(e) => e.kind() == io::ErrorKind::UnexpectedEof,
            };
            if lost {
                return Err(io::Error::other(SAMException::withClassName(
                    "java.lang.IllegalStateException",
                    "isGZIPInputStream(): Could not reset stream.",
                )));
            }
        }
        format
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

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression, GzBuilder};

    /// The limits were measured with HTSJDK.
    #[test]
    fn a_gzip_header_needs_512_more_bytes_in_the_buffer() {
        let size = Bgzf::MAX_COMPRESSED_BLOCK_SIZE.max(Defaults::BUFFER_SIZE as usize);
        let stream = |header: usize, data: &[u8], level| {
            let file = GzBuilder::new().filename(vec![b'n'; header - 11]);
            let mut out: GzEncoder<Vec<u8>> = file.write(Vec::new(), level);
            io::Write::write_all(&mut out, data).unwrap();
            out.finish().unwrap()
        };
        let lost = |bytes: &[u8]| match detect_prefix(&mut &bytes[..]) {
            Ok((format, _)) => {
                assert!(matches!(format, Format::Gzip));
                false
            }
            Err(e) => {
                assert_eq!(
                    e.to_string(),
                    "isGZIPInputStream(): Could not reset stream."
                );
                true
            }
        };
        let long = |header| stream(header, &[b'@'; 2000], Compression::none());
        assert!(!lost(&long(size - 512)));
        assert!(lost(&long(size - 511)));
        assert!(lost(&long(size + 100)));
        // The whole stream fits into the buffer.
        let short = |rest: usize| stream(size - rest, b"@HD\tVN:1.6\n", Compression::none());
        let behind = short(100).len() - (size - 100);
        assert!(!lost(&short(behind)));
        assert!(lost(&short(behind - 1)));
    }

    /// Whatever cannot be the header of another member ends the text. A member with a header has
    /// to be complete, also the last one.
    #[test]
    fn bytes_behind_a_gzip_member_end_the_text_unless_they_are_one() {
        let member = |text: &str| {
            let mut out = GzEncoder::new(Vec::new(), Compression::fast());
            io::Write::write_all(&mut out, text.as_bytes()).unwrap();
            out.finish().unwrap()
        };
        let line = |name: &str| format!("{name}\t4\t*\t0\t0\t*\t*\t0\t0\tA\tI\n");
        let first = member(&format!("@HD\tVN:1.6\n{}", line("a")));
        let second = member(&line("b"));
        // The names, and the error at the end
        let all = |bytes: Vec<u8>| {
            let input = SamInputResource::ofInputStream(Cursor::new(bytes));
            let mut names = String::new();
            let mut reader = match SamReaderFactory::make().openResource(input) {
                Ok(reader) => reader,
                Err(e) => return (names, Some(e.to_string())),
            };
            for record in reader.iterator().unwrap() {
                match record {
                    Ok(record) => names += record.tryGetReadName().unwrap().unwrap(),
                    Err(e) => return (names, Some(e.to_string())),
                }
            }
            (names, None)
        };
        let read = |behind: &[u8]| all([&first[..], behind].concat());
        let end = |names: &str| (names.to_owned(), None);
        assert_eq!(read(b""), end("a"));
        assert_eq!(read(&second), end("ab"));
        for behind in [&b"\0"[..], &[0; 600], b"text", b"\x1f", &second[..9]] {
            assert_eq!(read(behind), end("a"), "{behind:?}");
        }
        let mut method = second.clone();
        method[2] = 7;
        assert_eq!(read(&method), end("a"));
        assert_eq!(read(&[&second[..], b"text"].concat()), end("ab"));
        let assert_trailer = |(_, error): (String, Option<String>)| {
            let error = error.expect("an error");
            assert!(error.contains("Corrupt GZIP trailer"), "{error}");
        };
        // The CRC, the length, and a member without its end
        let size = second.len();
        for at in [size - 8, size - 4] {
            let mut damaged = second.clone();
            damaged[at] ^= 1;
            assert_trailer(read(&damaged));
            let mut damaged = first.clone();
            damaged[first.len() - size + at] ^= 1;
            assert_trailer(all(damaged));
        }
        for length in [size - 1, size - 5, size - 9, 12] {
            assert!(read(&second[..length]).1.is_some(), "{length}");
        }
    }

    /// Texts of HTSJDK.
    #[test]
    fn an_input_that_cannot_be_opened_names_the_file() {
        let directory = std::env::temp_dir().join(format!("sam-reader-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let absent = directory.join("absent.bam");
        let factory = SamReaderFactory::makeDefault();
        let message = |resource| match factory.openResource(resource) {
            Ok(_) => panic!("the file was opened"),
            Err(e) => e.to_string(),
        };
        for (path, reason) in [
            (&absent, "No such file or directory"),
            (&directory, "Is a directory"),
        ] {
            let text = format!(
                "java.io.FileNotFoundException: {} ({reason})",
                path.display()
            );
            assert_eq!(message(SamInputResource::ofFile(path)), text);
            assert_eq!(message(SamInputResource::ofPath(path)), text);
        }
        // A directory is no reference, even with an index beside it.
        std::fs::write(directory.join("r.fa.fai"), "c\t4\t3\t4\t5\n").unwrap();
        let reference = directory.join("r.fa");
        std::fs::create_dir_all(&reference).unwrap();
        let mut factory = SamReaderFactory::makeDefault();
        let error = factory.referenceSequenceNullable(Some(&reference));
        let error = error.map(|_| ()).unwrap_err().to_string();
        assert!(error.starts_with("Cannot read file because it is a directory: file://"));
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
