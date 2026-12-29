/*******************************************************************************
 * Copyright 2013-2016 EMBL-EBI
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *   http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 ******************************************************************************/

//! Native CRAM reader for local paths, streams and indexed queries.
//! An explicit reference source permits a caller to choose how to supply
//! reference fragments. A new path iterator reopens the file. An input
//! stream retains its existing iterator and position.
#![allow(non_snake_case)]
use super::{
    cram::{
        io::{CramInput, InputStreamUtils},
        r#ref::CRAMReferenceSource,
    },
    cram_iterator::Reference,
    seekablestream::{SeekableFileStream, SeekableStream},
    util::{CloseableIterator, FileExtensions, IOUtil, IteratorError, Log, LogLevel},
    BAMFileSpan, BAMIndex, BAMIteratorFilter, BAMQueryMultipleIntervalsIteratorFilter,
    BAMReaderIndex, BAMStartingAtIteratorFilter, CRAMIterator, CachingBAMFileIndex, Chunk,
    DiskBasedBAMFileIndex, FilteringIteratorState, PrimitiveSamReader, QueryInterval,
    ReaderImplementation, SAMException, SAMFileHeader, SAMRecord, SAMRecordFactory, SamFiles,
    SamIndexes, SamReadIterator, SamReaderError, SamReaderIndexing, SamReaderType,
    ValidationStringency,
};
use std::{
    any::Any,
    cell::RefCell,
    fs::File,
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

type Result<T> = std::result::Result<T, SamReaderError>;
type Input<'a> = Box<dyn SeekableStream + 'a>;
type Factory = Arc<dyn SAMRecordFactory + Send + Sync>;
type Source = Arc<dyn Any + Send + Sync>;

/// Keep the same input across queries when the constructor received a
/// seekable stream. File-backed queries get separate streams.
#[derive(Clone)]
struct SharedStream<'a> {
    input: Rc<RefCell<Input<'a>>>,
    source: Option<String>,
    mark: Option<i64>,
    deferred: bool,
}
impl<'a> SharedStream<'a> {
    fn new(input: impl SeekableStream + 'a) -> Self {
        let source = input.getSource().map(str::to_owned);
        Self {
            input: Rc::new(RefCell::new(Box::new(input))),
            source,
            mark: None,
            deferred: false,
        }
    }
}
impl SeekableStream for SharedStream<'_> {
    fn length(&self) -> io::Result<i64> {
        self.input.borrow().length()
    }
    fn position(&self) -> io::Result<i64> {
        self.input.borrow().position()
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.input.borrow_mut().seek(position)
    }
    fn close(&mut self) -> io::Result<()> {
        if !self.deferred {
            self.input.borrow_mut().close()?;
        }
        Ok(())
    }
    fn eof(&self) -> io::Result<bool> {
        self.input.borrow().eof()
    }
    fn getSource(&self) -> Option<&str> {
        self.source.as_deref()
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn read(&mut self) -> io::Result<i32> {
        self.input.borrow_mut().read()
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        len: i32,
    ) -> io::Result<i32> {
        self.input.borrow_mut().readNullable(buffer, offset, len)
    }
    fn skip(&mut self, n: i64) -> io::Result<i64> {
        if !self.deferred {
            return self.input.borrow_mut().skip(n);
        }
        // DeferredCloseSeekableStream inherits InputStream.skip.
        let mut buf = [0u8; 2048];
        let mut count = 0;
        while count < n {
            let r = self.readRange(&mut buf, 0, (n - count).min(2048) as i32)?;
            if r <= 0 {
                break;
            }
            count += i64::from(r);
        }
        Ok(count)
    }
}

// The Java reader's own browseable-index methods are stubs. Its SamReader
// adapter instead examines the concrete index returned by getIndex().
enum LoadedIndex<'a> {
    Cached(Box<CachingBAMFileIndex<'a>>),
    Disk(Box<DiskBasedBAMFileIndex<'a>>),
}
impl<'a> LoadedIndex<'a> {
    fn as_index(&mut self) -> &mut (dyn BAMIndex + 'a) {
        match self {
            Self::Cached(i) => i.as_mut(),
            Self::Disk(i) => i.as_mut(),
        }
    }
}

pub struct CRAMFileReader<'a> {
    path: Option<PathBuf>,
    /// For warnings.
    name: Option<String>,
    reference: Reference<'a>,
    stream: Option<SharedStream<'a>>,
    iterator: CRAMIterator<'a>,
    index: Option<LoadedIndex<'a>>,
    index_path: Option<PathBuf>,
    caching: bool,
    mapping: bool,
    policy: Option<ValidationStringency>,
}
impl<'a> CRAMFileReader<'a> {
    /// The constructors without an explicit policy leave the Java
    /// validation field null. The direct getter preserves this distinction.
    pub fn new(path: impl AsRef<Path>, reference: &'a mut dyn CRAMReferenceSource) -> Result<Self> {
        Self::withIndex(path, None, reference)
    }
    pub fn withIndex(
        path: impl AsRef<Path>,
        index: Option<&Path>,
        reference: &'a mut dyn CRAMReferenceSource,
    ) -> Result<Self> {
        Self::open(path.as_ref(), index, Reference::borrowed(reference), None)
    }
    pub fn withOptions(
        path: impl AsRef<Path>,
        index: Option<&Path>,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: ValidationStringency,
    ) -> Result<Self> {
        Self::open(
            path.as_ref(),
            index,
            Reference::borrowed(reference),
            Some(policy),
        )
    }
    pub(super) fn open(
        path: &Path,
        index: Option<&Path>,
        reference: Reference<'a>,
        policy: Option<ValidationStringency>,
    ) -> Result<Self> {
        let index_path = index
            .map(Path::to_owned)
            .or_else(|| SamFiles::findIndex(path));
        if let Some(idx) = index_path.as_ref() {
            if Log::isEnabled(LogLevel::WARNING)
                && SamFiles::lastModified(idx) < SamFiles::lastModified(path)
            {
                Log::getInstance("CRAMFileReader").warn([format!(
                    "CRAM index file {} is older than CRAM {}",
                    IOUtil::displayPath(idx).display(),
                    IOUtil::displayPath(path).display()
                )]);
            }
        }
        let index = if policy.is_some() {
            Self::open_index_stream(index_path.as_deref())?
        } else {
            None
        };
        let input = InputStreamUtils::fromReader(BufReader::new(File::open(path)?));
        let name = Some(path.display().to_string());
        let mut reader = Self::create(input, reference, policy, index, name)?;
        reader.path = Some(path.to_owned());
        reader.index_path = index_path;
        Ok(reader)
    }
    pub(super) fn open_index_stream(index: Option<&Path>) -> Result<Option<Input<'a>>> {
        match index {
            Some(path) => Ok(Some(Box::new(SeekableFileStream::new(path)?))),
            None => Ok(None),
        }
    }
    pub fn fromFileOrStream(
        path: Option<&Path>,
        input: Option<Box<dyn Read + 'a>>,
        reference: &'a mut dyn CRAMReferenceSource,
    ) -> Result<Self> {
        if let Some(path) = path {
            return Self::new(path, reference);
        }
        let input = input.ok_or_else(|| {
            SamReaderError::illegal_argument("Either file or input stream is required.")
        })?;
        Self::create(
            InputStreamUtils::fromReader(BufReader::new(input)),
            Reference::borrowed(reference),
            None,
            None,
            None,
        )
    }
    pub fn fromInputStream(
        input: impl Read + 'a,
        index: Option<Input<'a>>,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: ValidationStringency,
    ) -> Result<Self> {
        Self::fromCramInput(
            InputStreamUtils::fromReader(input),
            index,
            reference,
            policy,
        )
    }
    pub fn fromCramInput(
        input: impl CramInput + 'a,
        index: Option<Input<'a>>,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: ValidationStringency,
    ) -> Result<Self> {
        let reference = Reference::borrowed(reference);
        Self::create(input, reference, Some(policy), index, None)
    }
    pub fn fromInputStreamWithIndexFile(
        input: impl Read + 'a,
        index: Option<&Path>,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: ValidationStringency,
    ) -> Result<Self> {
        Self::fromInputStream(input, Self::open_index_stream(index)?, reference, policy)
    }
    pub fn fromSeekable(
        input: impl SeekableStream + 'a,
        index: Option<Input<'a>>,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: ValidationStringency,
    ) -> Result<Self> {
        Self::shared_seekable(input, index, Reference::borrowed(reference), policy)
    }
    pub(super) fn shared_seekable(
        input: impl SeekableStream + 'a,
        index: Option<Input<'a>>,
        reference: Reference<'a>,
        policy: ValidationStringency,
    ) -> Result<Self> {
        let stream = SharedStream::new(input);
        let mut reader = Self::create(
            InputStreamUtils::fromSeekable(stream.clone()),
            reference,
            Some(policy),
            index,
            stream.getSource().map(str::to_owned),
        )?;
        reader.stream = Some(stream);
        Ok(reader)
    }
    pub fn fromSeekableWithIndexFile(
        input: impl SeekableStream + 'a,
        index: Option<&Path>,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: ValidationStringency,
    ) -> Result<Self> {
        Self::fromSeekable(input, Self::open_index_stream(index)?, reference, policy)
    }

    pub(super) fn create(
        input: impl CramInput + 'a,
        reference: Reference<'a>,
        policy: Option<ValidationStringency>,
        index: Option<Input<'a>>,
        name: Option<String>,
    ) -> Result<Self> {
        let iterator = CRAMIterator::shared(input, reference.clone(), policy, name.clone())?;
        let index = if let Some(stream) = index {
            let dictionary = iterator.getSAMFileHeader().getSequenceDictionary();
            let bai =
                SamIndexes::asBaiSeekableStreamOrNull(stream, dictionary)?.ok_or_else(|| {
                    SamReaderError::illegal_argument("CRAM index must be a BAI or CRAI stream")
                })?;
            Some(LoadedIndex::Cached(Box::new(
                CachingBAMFileIndex::fromSeekable(bai, Some(dictionary))?,
            )))
        } else {
            None
        };
        Ok(Self {
            path: None,
            name,
            reference,
            stream: None,
            iterator,
            index,
            index_path: None,
            caching: false,
            mapping: false,
            policy,
        })
    }

    pub fn enableIndexCaching(&mut self, enabled: bool) {
        self.caching = enabled;
    }
    pub fn enableIndexMemoryMapping(&mut self, enabled: bool) {
        self.mapping = enabled;
    }
    pub fn enableCrcChecking(&mut self, _enabled: bool) {}
    pub fn setSAMRecordFactory(&mut self, _factory: Factory) {}
    pub fn hasIndex(&self) -> bool {
        self.index.is_some() || self.index_path.is_some()
    }
    pub fn isQueryable(&self) -> bool {
        self.hasIndex()
    }

    fn load_index(&mut self) -> Result<Option<&mut LoadedIndex<'a>>> {
        if self.index.is_none() {
            let path = self.index_path.as_ref().ok_or_else(|| {
                SAMException::withMessage("No index is available for this CRAM file.")
            })?;
            let name = path.to_string_lossy();
            let dict = self.iterator.getSAMFileHeader().getSequenceDictionary();
            let index = if name.ends_with(FileExtensions::BAI_INDEX) {
                if self.caching {
                    LoadedIndex::Cached(Box::new(CachingBAMFileIndex::withMemoryMapping(
                        path,
                        Some(dict),
                        self.mapping,
                    )?))
                } else {
                    LoadedIndex::Disk(Box::new(DiskBasedBAMFileIndex::withMemoryMapping(
                        path,
                        Some(dict),
                        self.mapping,
                    )?))
                }
            } else if name.ends_with(FileExtensions::CRAM_INDEX) {
                let stream =
                    SamIndexes::asBaiSeekableStreamOrNull(SeekableFileStream::new(path)?, dict)?
                        .ok_or_else(|| {
                            SamReaderError::illegal_argument(
                                "CRAM index must be a BAI or CRAI stream",
                            )
                        })?;
                if self.caching {
                    LoadedIndex::Cached(Box::new(CachingBAMFileIndex::fromSeekable(
                        stream,
                        Some(dict),
                    )?))
                } else {
                    LoadedIndex::Disk(Box::new(DiskBasedBAMFileIndex::fromSeekable(
                        stream,
                        Some(dict),
                    )?))
                }
            } else {
                return Ok(None);
            };
            self.index = Some(index);
        }
        Ok(self.index.as_mut())
    }
    /// An unrecognized lazy index suffix returns null in the Java reader.
    pub fn getIndexOrNull(&mut self) -> Result<Option<&mut (dyn BAMIndex + 'a)>> {
        Ok(self.load_index()?.map(LoadedIndex::as_index))
    }
    pub fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        self.getIndexOrNull()?
            .ok_or_else(|| SamReaderError::Unsupported(None))
    }
    pub fn hasBrowseableIndex(&self) -> bool {
        false
    }
    pub fn getBrowseableIndex(&mut self) -> Option<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        None
    }
    pub(crate) fn sharedFileHeader(&self) -> Arc<SAMFileHeader> {
        self.iterator.sharedSAMFileHeader()
    }
    pub fn getFileHeader(&self) -> &SAMFileHeader {
        self.iterator.getSAMFileHeader()
    }
    // Equivalence: EQH-CRAM-AHEAD
    pub fn getIterator(&mut self) -> Result<&mut CRAMIterator<'a>> {
        if let Some(path) = self.path.as_ref() {
            let file = File::open(path)?;
            let (reference, name) = (self.reference.clone(), self.name.clone());
            self.iterator = if super::cram_ahead::Ahead::enabled(&file) {
                let (input, ahead) = super::cram_ahead::Ahead::new(file);
                let mut iterator = CRAMIterator::shared(
                    InputStreamUtils::fromReader(input),
                    reference,
                    self.policy,
                    name,
                )?;
                iterator.read_ahead(ahead);
                iterator
            } else {
                let input = InputStreamUtils::fromReader(BufReader::new(file));
                CRAMIterator::shared(input, reference, self.policy, name)?
            };
        }
        Ok(&mut self.iterator)
    }
    pub fn getFilePointerSpanningReads(&self) -> BAMFileSpan {
        BAMFileSpan::fromChunk(Chunk::new(
            self.iterator.getFirstContainerOffset() << 16,
            i64::MAX,
        ))
    }
    fn seekable(&self) -> Result<SharedStream<'a>> {
        if let Some(path) = self.path.as_ref() {
            return Ok(SharedStream::new(SeekableFileStream::new(path)?));
        }
        let mut stream = self.stream.clone().ok_or(SamReaderError::Unsupported(Some(
            "Random access requires a seekable CRAM stream.",
        )))?;
        stream.deferred = true;
        Ok(stream)
    }
    pub fn iterator(&self, span: &BAMFileSpan) -> Result<CRAMIntervalIterator<'a>> {
        self.filtered(None, span.toCoordinateArray().as_deref(), Filter::Raw)
    }
    pub fn getIteratorForSpan(&self, span: &BAMFileSpan) -> Result<CRAMIntervalIterator<'a>> {
        self.iterator(span)
    }
    pub fn queryUnmapped(&mut self) -> Result<&mut CRAMIterator<'a>> {
        let start = self.getIndex()?.getStartOfLastLinearBin()?;
        let mut input = self.seekable()?;
        input.seek(0)?;
        self.iterator = CRAMIterator::shared(
            InputStreamUtils::fromSeekable(input.clone()),
            self.reference.clone(),
            self.policy,
            self.name.clone(),
        )?;
        if start != -1 {
            input.seek(((start as u64) >> 16) as i64)?;
        }
        while !self.iterator.advanceToAlignmentInContainer(
            SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX,
            SAMRecord::NO_ALIGNMENT_START,
        )? && self.iterator.hasNext()?
        {}
        Ok(&mut self.iterator)
    }
    pub fn queryAlignmentStart(
        &mut self,
        sequence: &str,
        start: i32,
    ) -> Result<CRAMIntervalIterator<'a>> {
        let reference = self.getFileHeader().getSequenceIndex(sequence);
        let queries = [
            QueryInterval::new(reference, start, -1).map_err(SamReaderError::illegal_argument)?
        ];
        let coords = self.coordinatesFromQueryIntervals(&queries)?;
        self.filtered(
            Some(&queries),
            coords.as_deref(),
            Filter::Start(BAMStartingAtIteratorFilter::new(reference, start)),
        )
    }
    pub fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<CRAMIntervalIterator<'a>> {
        let coords = self.coordinatesFromQueryIntervals(intervals)?;
        self.createIndexIterator(intervals, contained, coords.as_deref().unwrap_or_default())
    }
    pub fn createIndexIterator(
        &self,
        intervals: &[QueryInterval],
        contained: bool,
        coordinates: &[i64],
    ) -> Result<CRAMIntervalIterator<'a>> {
        self.filtered(
            Some(intervals),
            Some(coordinates),
            Filter::Intervals(BAMQueryMultipleIntervalsIteratorFilter::new(
                intervals, contained,
            )),
        )
    }
    fn coordinatesFromQueryIntervals(
        &mut self,
        intervals: &[QueryInterval],
    ) -> Result<Option<Vec<i64>>> {
        let index = self.getIndex()?;
        let mut spans = Vec::with_capacity(intervals.len());
        for q in intervals {
            spans.push(index.getSpanOverlapping(q.referenceIndex, q.start, q.end)?);
        }
        Ok(BAMFileSpan::merge(&mut spans)?.toCoordinateArray())
    }
    fn filtered(
        &self,
        intervals: Option<&[QueryInterval]>,
        coordinates: Option<&[i64]>,
        filter: Filter,
    ) -> Result<CRAMIntervalIterator<'a>> {
        let stream = if let Some(coords) = coordinates.filter(|c| !c.is_empty()) {
            Some(CRAMIterator::span(
                self.seekable()?,
                self.reference.clone(),
                self.policy,
                intervals,
                coords,
                self.name.clone(),
            )?)
        } else {
            None
        };
        CRAMIntervalIterator::new(stream, filter)
    }
    pub fn close(&mut self) -> Result<()> {
        self.iterator.close();
        if let Some(stream) = &mut self.stream {
            let _ = stream.close();
        }
        if let Some(index) = &mut self.index {
            let _ = index.as_index().close();
        }
        Ok(())
    }
    pub fn setValidationStringency(&mut self, policy: impl Into<Option<ValidationStringency>>) {
        self.policy = policy.into();
        self.iterator.setValidationStringency(self.policy);
    }
    pub fn getValidationStringency(&self) -> Option<ValidationStringency> {
        self.policy
    }
    pub fn r#type(&self) -> SamReaderType {
        SamReaderType::CRAM_TYPE
    }
    pub fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool) {
        self.iterator
            .setFileSource(if enabled { reader } else { None });
    }
}
enum Filter {
    Raw,
    Start(BAMStartingAtIteratorFilter),
    Intervals(BAMQueryMultipleIntervalsIteratorFilter),
}

/// A file span uses whole containers. Query iterators add record-level
/// filtering and prefetch one record, even before the first call to next.
pub struct CRAMIntervalIterator<'a> {
    stream: Option<CRAMIterator<'a>>,
    filter: Filter,
    next: Option<SAMRecord>,
}
impl<'a> CRAMIntervalIterator<'a> {
    fn new(stream: Option<CRAMIterator<'a>>, filter: Filter) -> Result<Self> {
        let mut iter = Self {
            stream,
            filter,
            next: None,
        };
        if !matches!(iter.filter, Filter::Raw) {
            iter.advance()?;
        }
        Ok(iter)
    }
    fn advance(&mut self) -> Result<()> {
        let Some(stream) = self.stream.as_mut() else {
            return Ok(());
        };
        while let Some(record) = stream.nextRecordMut()? {
            let state = match &mut self.filter {
                Filter::Raw => unreachable!(),
                Filter::Start(filter) => filter.compareToFilter(record)?,
                Filter::Intervals(filter) => filter.compareToFilter(record)?,
            };
            match state {
                FilteringIteratorState::MATCHES_FILTER => {
                    self.next = Some(record.clone());
                    break;
                }
                FilteringIteratorState::CONTINUE_ITERATION => continue,
                FilteringIteratorState::STOP_ITERATION => break,
            }
        }
        Ok(())
    }
    pub fn hasNext(&mut self) -> Result<bool> {
        if matches!(self.filter, Filter::Raw) {
            if let Some(stream) = self.stream.as_mut() {
                return stream.hasNext();
            }
        }
        Ok(self.next.is_some())
    }
    pub fn nextRecord(&mut self) -> Result<Option<SAMRecord>> {
        if matches!(self.filter, Filter::Raw) {
            return match self.stream.as_mut() {
                Some(stream) => stream.nextRecord(),
                None => Ok(None),
            };
        }
        let current = self.next.take();
        if current.is_some() {
            self.advance()?;
        }
        Ok(current)
    }
    /// Explicit Java-style exhaustion diagnostics for callers that expect
    /// a record and cannot use the optional Iterator return value.
    pub fn nextRequired(&mut self) -> Result<SAMRecord> {
        self.nextRecord()?.ok_or_else(|| {
            SamReaderError::illegal_state(match self.filter {
                Filter::Raw if self.stream.is_none() => "No records.",
                Filter::Raw => "java.util.NoSuchElementException",
                _ => "Next called on empty CRAMIntervalIterator",
            })
        })
    }
    pub fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Err(IteratorError::RuntimeException(match self.filter {
            Filter::Raw if self.stream.is_none() => "Remove not supported.",
            Filter::Raw => "Removal of records not implemented.",
            _ => "Method \"remove\" not implemented for CRAMIntervalIterator.",
        }))
    }
    pub fn close(&mut self) {
        if let Some(stream) = self.stream.as_mut() {
            stream.close();
        }
    }
}
impl Iterator for CRAMIntervalIterator<'_> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        if matches!(self.filter, Filter::Raw) {
            return self.stream.as_mut()?.next();
        }
        self.nextRecord().transpose()
    }
}
impl CloseableIterator for CRAMIntervalIterator<'_> {
    fn hasNext(&mut self) -> bool {
        if matches!(self.filter, Filter::Raw) {
            if let Some(stream) = self.stream.as_mut() {
                return CloseableIterator::hasNext(stream);
            }
        }
        self.next.is_some()
    }
    fn close(&mut self) {
        Self::close(self);
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Self::remove(self)
    }
}
impl<'a> SamReaderIndexing<'a> for CRAMFileReader<'a> {
    fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        Self::getIndex(self)
    }
    fn hasBrowseableIndex(&mut self) -> Result<bool> {
        Ok(self.hasIndex() && matches!(self.load_index()?, Some(LoadedIndex::Cached(_))))
    }
    fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        match self.load_index()? {
            Some(LoadedIndex::Cached(index)) => Ok(index.as_mut()),
            _ => Err(SAMException::withMessage(
                "Cannot return index: index created by BAM is not browseable.",
            )
            .into()),
        }
    }
    fn iteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_cram(self.iterator(span)?))
    }
    fn getFilePointerSpanningReads(&self) -> Result<BAMFileSpan> {
        Ok(Self::getFilePointerSpanningReads(self))
    }
}
impl<'a> PrimitiveSamReader<'a> for CRAMFileReader<'a> {
    fn r#type(&mut self) -> Result<SamReaderType> {
        Ok(SamReaderType::CRAM_TYPE)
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
        Ok(SamReadIterator::from_cram(Self::getIterator(self)?))
    }
    fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_cram(Self::query(
            self, intervals, contained,
        )?))
    }
    fn queryAlignmentStart(&mut self, sequence: &str, start: i32) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_cram(Self::queryAlignmentStart(
            self, sequence, start,
        )?))
    }
    fn queryUnmapped(&mut self) -> Result<SamReadIterator<'_>> {
        Ok(SamReadIterator::from_cram(Self::queryUnmapped(self)?))
    }
    fn close(&mut self) -> Result<()> {
        Self::close(self)
    }
    fn getValidationStringency(&self) -> ValidationStringency {
        self.policy.unwrap_or(ValidationStringency::SILENT)
    }
}
impl<'a> ReaderImplementation<'a> for CRAMFileReader<'a> {
    fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool) {
        Self::enableFileSource(self, reader, enabled);
    }
    fn enableIndexCaching(&mut self, enabled: bool) -> Result<()> {
        Self::enableIndexCaching(self, enabled);
        Ok(())
    }
    fn enableIndexMemoryMapping(&mut self, enabled: bool) -> Result<()> {
        Self::enableIndexMemoryMapping(self, enabled);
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        cram::{r#ref::CRAMLazyReferenceSource, structure::CRAMEncodingStrategy},
        seekablestream::SeekableMemoryStream,
        CRAMFileWriter, SAMFileWriter, SamInputResource, SamReader, SamReaderFactory, SortOrder,
    };

    /// A CRAM file with the unmapped records r0, r1 and so on, ten in a container.
    pub fn cram(records: usize) -> Vec<u8> {
        let mut strategy = CRAMEncodingStrategy::new();
        strategy.setMinimumSingleReferenceSliceSize(10).unwrap();
        strategy.setReadsPerSlice(10).unwrap();
        let header = Arc::new(SAMFileHeader::new());
        let mut file = Vec::new();
        let mut none = CRAMLazyReferenceSource::new();
        let mut writer = CRAMFileWriter::withEncodingStrategy(
            strategy, &mut file, None, true, &mut none, &header, None,
        )
        .unwrap();
        for i in 0..records {
            let mut record = SAMRecord::new(header.clone());
            record.setReadName(format!("r{i}").as_str());
            record.setFlags(4);
            record.setReadBases(b"ACGT".to_vec());
            record.setBaseQualities(Some(vec![30; 4]));
            writer.addAlignment(record).unwrap();
        }
        writer.close().unwrap();
        drop(writer);
        file
    }

    #[test]
    fn index_warning_respects_millisecond_precision_and_scoped_level() {
        use crate::htsjdk::samtools::util::held_messages::hold;
        use std::{
            fs,
            time::{Duration, UNIX_EPOCH},
        };
        let file = std::env::temp_dir().join(format!("index-age-{}.cram", std::process::id()));
        let index = file.with_extension("crai");
        fs::write(&file, cram(1)).unwrap();
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        File::open(&file)
            .unwrap()
            .set_modified(time + Duration::from_micros(900))
            .unwrap();
        let idx = File::create(&index).unwrap();
        let held = hold();
        let open = |level| {
            Log::withLogLevel(level, || {
                let mut reference = CRAMLazyReferenceSource::new();
                CRAMFileReader::withIndex(&file, Some(&index), &mut reference).unwrap();
            });
            held.take()
        };
        idx.set_modified(time).unwrap();
        assert!(open(LogLevel::WARNING).is_empty());
        idx.set_modified(time - Duration::from_millis(1)).unwrap();
        assert!(open(LogLevel::ERROR).is_empty());
        let warnings = open(LogLevel::WARNING);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].text().ends_with(&format!(
            "\tCRAMFileReader\tCRAM index file {} is older than CRAM {}\n",
            index.display(),
            file.display()
        )));
        // Both times fall in the same second.
        File::open(&file)
            .unwrap()
            .set_modified(time + Duration::from_millis(1))
            .unwrap();
        idx.set_modified(time).unwrap();
        assert_eq!(open(LogLevel::WARNING).len(), 1);
        drop(idx);
        fs::remove_file(&index).unwrap();
        assert_eq!(
            open(LogLevel::WARNING)[0]
                .text()
                .split_once("CRAM index file ")
                .unwrap()
                .1,
            warnings[0].text().split_once("CRAM index file ").unwrap().1
        );
        File::open(&file).unwrap().set_modified(UNIX_EPOCH).unwrap();
        assert!(open(LogLevel::WARNING).is_empty());
        fs::remove_file(file).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn readable_files_survive_a_removed_working_directory() {
        use crate::htsjdk::samtools::{
            reference::FastaSequenceFile, seekablestream::SeekablePathStream,
            util::held_messages::hold,
        };
        use std::{env, fs, process::Command};
        // Run in a child so the other tests keep their working directory.
        const CHILD: &str = "HTSJDK_REMOVED_DIRECTORY_TEST";
        if let Some(root) = env::var_os(CHILD) {
            let root = Path::new(&root);
            assert_eq!(env::current_dir().unwrap(), root.join("empty"));
            fs::remove_dir(root.join("empty")).unwrap();
            let held = hold();
            let mut source = CRAMLazyReferenceSource::new();
            let mut file =
                CRAMFileReader::withIndex("../a.cram", Some(Path::new("../a.crai")), &mut source)
                    .unwrap();
            assert!(held
                .take()
                .iter()
                .any(|m| m.text().contains("is older than CRAM")));
            assert_eq!(
                file.getIterator()
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .getReadName(),
                Some("r0")
            );
            assert!(SamInputResource::ofFile(root.join("a.fa"))
                .data()
                .asUrl()
                .unwrap()
                .ends_with("/a.fa"));
            for path in [root.join("a.fa"), PathBuf::from("../a.fa")] {
                assert!(crate::htsjdk::tribble::Tribble::indexFileForFile(&path)
                    .unwrap()
                    .ends_with("a.fa.idx"));
                let (_, first) = FastaSequenceFile::openWithFirstSequence(&path, true).unwrap();
                assert_eq!(first.unwrap().getBases(), b"ACGT");
                SeekableFileStream::new(&path).unwrap();
                SeekablePathStream::new(&path).unwrap();
            }
            return;
        }
        let root = env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("removed-cwd-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("empty")).unwrap();
        fs::write(root.join("a.fa"), ">one\nACGT\n").unwrap();
        fs::write(root.join("a.cram"), cram(1)).unwrap();
        File::create(root.join("a.crai"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        let output = Command::new(env::current_exe().unwrap())
            .arg("readable_files_survive_a_removed_working_directory")
            .current_dir(root.join("empty"))
            .env(CHILD, &root)
            .output()
            .unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[test]
    fn has_next_reports_a_damaged_container_like_in_htsjdk() {
        // The last container of a file has 38 bytes. The third one breaks off or fails its checksum.
        let third = cram(20).len() - 38;
        let whole = cram(50);
        let mut changed = whole.clone();
        changed[third + 60] ^= 0x55;
        let cut = whole[..third + 20].to_vec();
        // An index without references, in place of the one of a file without mapped records.
        let index = b"BAI\x01\0\0\0\0".to_vec();
        // HTSJDK 5.0.0 returns 50 or 20 records with each iterator, and then hasNext fails.
        for (file, expected) in [
            (whole, (50, true)),
            (cut, (20, false)),
            (changed, (20, false)),
        ] {
            let mut resource = SamInputResource::ofSeekableStream(SeekableMemoryStream::new(
                file.clone(),
                "x.cram",
            ));
            resource.indexSeekableStream(SeekableMemoryStream::new(index.clone(), None));
            let mut reader = SamReaderFactory::makeDefault()
                .setValidationStringency(ValidationStringency::SILENT)
                .openResource(resource)
                .unwrap();
            let count = |mut records: SamReadIterator<'_>| {
                let mut found = 0;
                loop {
                    match records.try_has_next() {
                        Ok(true) => records.next().unwrap().unwrap(),
                        end => {
                            // The stream behind a damaged container cannot be read either.
                            assert_eq!(records.try_has_next().is_ok(), end.is_ok());
                            return (found, end.is_ok());
                        }
                    };
                    found += 1;
                }
            };
            assert_eq!(count(reader.iterator().unwrap()), expected);
            assert_eq!(count(reader.queryUnmapped().unwrap()), expected);
            let span = reader.getFilePointerSpanningReads().unwrap();
            assert_eq!(count(reader.iteratorForSpan(&span).unwrap()), expected);
            let mut none = CRAMLazyReferenceSource::new();
            let mut records =
                CRAMIterator::fromReader(&file[..], &mut none, ValidationStringency::SILENT)
                    .unwrap();
            assert_eq!(count(records.assertSorted(SortOrder::unsorted)), expected);
        }
    }
}
