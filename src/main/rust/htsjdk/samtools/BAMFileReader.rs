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

//! BAM reader with lazy records and BAI or CSI queries.
//!
//! Existing constructors remain synchronous and permit borrowed sources.
//! The explicit asynchronous overloads transfer owned data sources to a
//! bounded BGZF worker. The index remains on the calling thread.
//!
//! An iterator borrows the reader exclusively, preventing competing iterators
//! from moving the stream while a query is in progress. Drop the iterator
//! before starting another query.
#![allow(non_snake_case, non_camel_case_types)]

use super::{
    seekablestream::SeekableStream,
    util::{
        zip::InflaterFactory, AsyncBlockCompressedInputStream, BinaryCodec,
        BlockCompressedInputStream, BlockGunzipper, BufferedLineReader, FileExtensions,
    },
    BAMFileConstants, BAMFileSpan, BAMIndex, BAMIndexContent, BAMIndexError, BAMIteratorFilter,
    BAMQueryMultipleIntervalsIteratorFilter, BAMRecord, BAMRecordCodec, BAMRecordError,
    BAMStartingAtIteratorFilter, BrowseableBAMIndex, CSIIndex, CachingBAMFileIndex, Chunk,
    DefaultSAMRecordFactory, DiskBasedBAMFileIndex, FilteringIteratorState, QueryInterval,
    SAMFileHeader, SAMFileSource, SAMHeaderError, SAMRecord, SAMRecordError, SAMRecordFactory,
    SAMSequenceDictionary, SAMSequenceRecord, SAMTextHeaderCodec, SamFiles, SamIndexes,
    ValidationStringency,
};
use std::{
    any::Any,
    borrow::Cow,
    cell::RefCell,
    fmt,
    io::{self, Read},
    ops::DerefMut,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

#[derive(Debug)]
pub enum BAMFileReaderError {
    Io(io::Error),
    Record(BAMRecordError),
    Header(SAMHeaderError),
    Index(BAMIndexError),
    Format(String),
    Sam(String),
    IllegalState(String),
    IllegalArgument(String),
    Unsupported(String),
    ClosedIterator,
    NoSuchElement(String),
}
type Error = BAMFileReaderError;
type Result<T> = std::result::Result<T, Error>;

impl BAMFileReaderError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Io(e) => BinaryCodec::read_exception_class(e).unwrap_or_else(|| {
                if e.to_string() == "Invalid BAM file header" {
                    "java.io.IOException"
                } else if e.kind() == io::ErrorKind::UnexpectedEof {
                    "htsjdk.samtools.util.RuntimeEOFException"
                } else {
                    "htsjdk.samtools.util.RuntimeIOException"
                }
            }),
            Self::Record(e) => e.className(),
            Self::Header(e) => e.className(),
            Self::Index(e) => e.className(),
            Self::Format(_) => "htsjdk.samtools.SAMFormatException",
            Self::Sam(_) => "htsjdk.samtools.SAMException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::Unsupported(_) => "java.lang.UnsupportedOperationException",
            Self::ClosedIterator => "java.lang.AssertionError",
            Self::NoSuchElement(_) => "java.util.NoSuchElementException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Io(e) => Some(
                BlockGunzipper::intel_error_message(e).map_or_else(|| e.to_string(), str::to_owned),
            ),
            Self::Index(e) => e.getMessage(),
            Self::Record(e) => e.getMessage(),
            _ => Some(self.to_string()),
        }
    }
}
impl fmt::Display for BAMFileReaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => fmt::Display::fmt(e, f),
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::Header(e) => fmt::Display::fmt(e, f),
            Self::Index(e) => fmt::Display::fmt(e, f),
            Self::Format(s)
            | Self::Sam(s)
            | Self::IllegalState(s)
            | Self::IllegalArgument(s)
            | Self::Unsupported(s)
            | Self::NoSuchElement(s) => f.write_str(s),
            Self::ClosedIterator => f.write_str("Iterator has been closed"),
        }
    }
}
impl std::error::Error for BAMFileReaderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Record(e) => Some(e),
            Self::Header(e) => Some(e),
            Self::Index(e) => Some(e),
            _ => None,
        }
    }
}
impl From<io::Error> for BAMFileReaderError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<BAMRecordError> for BAMFileReaderError {
    fn from(e: BAMRecordError) -> Self {
        Self::Record(e)
    }
}
impl From<SAMRecordError> for BAMFileReaderError {
    fn from(e: SAMRecordError) -> Self {
        Self::Record(e.into())
    }
}
impl From<SAMHeaderError> for BAMFileReaderError {
    fn from(e: SAMHeaderError) -> Self {
        Self::Header(e)
    }
}
impl From<BAMIndexError> for BAMFileReaderError {
    fn from(e: BAMIndexError) -> Self {
        Self::Index(e)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BAMIndexType {
    BAI,
    CSI,
}
impl BAMIndexType {
    pub const fn name(self) -> &'static str {
        match self {
            Self::BAI => "BAI",
            Self::CSI => "CSI",
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BAMReaderType {
    BAM_TYPE,
    BAM_CSI_TYPE,
}
impl BAMReaderType {
    pub const fn name(self) -> &'static str {
        "BAM"
    }
    pub const fn fileExtension(self) -> &'static str {
        "bam"
    }
    pub(crate) const fn indexExtension(self) -> &'static str {
        match self {
            Self::BAM_TYPE => "bai",
            Self::BAM_CSI_TYPE => "csi",
        }
    }
    pub fn hasValidFileExtension<'s>(self, name: impl Into<Option<&'s str>>) -> bool {
        name.into()
            .is_some_and(|s| s.ends_with(FileExtensions::BAM))
    }
}
impl fmt::Display for BAMReaderType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "TypeImpl{{name='BAM', fileExtension='bam', indexExtension='{}'}}",
            self.indexExtension()
        )
    }
}

// Both the reader and its loaded index retain the same stream. Closing the
// index resets an in-memory stream but closes a file stream. A subsequent
// getIndexType must observe the result of that particular close operation.
type IndexStream<'a> = Rc<RefCell<Box<dyn SeekableStream + 'a>>>;
struct IndexHandle<'a> {
    stream: IndexStream<'a>,
    source: Option<String>,
    mark: Option<i64>,
}
impl SeekableStream for IndexHandle<'_> {
    fn length(&self) -> io::Result<i64> {
        self.stream.borrow().length()
    }
    fn position(&self) -> io::Result<i64> {
        self.stream.borrow().position()
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.stream.borrow_mut().seek(position)
    }
    fn close(&mut self) -> io::Result<()> {
        self.stream.borrow_mut().close()
    }
    fn eof(&self) -> io::Result<bool> {
        self.stream.borrow().eof()
    }
    fn getSource(&self) -> Option<&str> {
        self.source.as_deref()
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        self.stream
            .borrow_mut()
            .readNullable(buffer, offset, length)
    }
    fn readRange(&mut self, buffer: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.stream.borrow_mut().readRange(buffer, offset, length)
    }
    fn readBuffer(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
        self.stream.borrow_mut().readBuffer(buffer)
    }
    fn read(&mut self) -> io::Result<i32> {
        self.stream.borrow_mut().read()
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        self.stream.borrow_mut().skip(count)
    }
}

type Factory = Arc<dyn SAMRecordFactory + Send + Sync>;
type Source = Arc<dyn Any + Send + Sync>;

/// Browseable indexes available on a BAM reader. A BAI query borrows the
/// cached reference. A generic CSI query returns an owned projection to
/// plain bins. Use asCSIIndex for the sparse bins and their lower offsets.
pub trait BAMReaderIndex<'input>: BrowseableBAMIndex {
    fn getNumberOfReferences(&mut self) -> std::result::Result<i32, BAMIndexError>;
    fn getNoCoordinateCount(&mut self) -> std::result::Result<Option<i64>, BAMIndexError>;
    fn getQueryResults(
        &mut self,
        reference: i32,
    ) -> std::result::Result<Option<Cow<'_, BAMIndexContent>>, BAMIndexError>;
    fn asCachedBAI(&mut self) -> Option<&mut CachingBAMFileIndex<'input>> {
        None
    }
    fn asCSIIndex(&mut self) -> Option<&mut CSIIndex<'input>> {
        None
    }
}
impl<'input> BAMReaderIndex<'input> for CachingBAMFileIndex<'input> {
    fn getNumberOfReferences(&mut self) -> std::result::Result<i32, BAMIndexError> {
        self.deref_mut().getNumberOfReferences()
    }
    fn getNoCoordinateCount(&mut self) -> std::result::Result<Option<i64>, BAMIndexError> {
        self.deref_mut().getNoCoordinateCount()
    }
    fn getQueryResults(
        &mut self,
        reference: i32,
    ) -> std::result::Result<Option<Cow<'_, BAMIndexContent>>, BAMIndexError> {
        Ok(Self::getQueryResults(self, reference)?.map(Cow::Borrowed))
    }
    fn asCachedBAI(&mut self) -> Option<&mut CachingBAMFileIndex<'input>> {
        Some(self)
    }
}
impl<'input> BAMReaderIndex<'input> for CSIIndex<'input> {
    fn getNumberOfReferences(&mut self) -> std::result::Result<i32, BAMIndexError> {
        Ok(Self::getNumberOfReferences(self))
    }
    fn getNoCoordinateCount(&mut self) -> std::result::Result<Option<i64>, BAMIndexError> {
        Self::getNoCoordinateCount(self)
    }
    fn getQueryResults(
        &mut self,
        reference: i32,
    ) -> std::result::Result<Option<Cow<'_, BAMIndexContent>>, BAMIndexError> {
        Self::getQueryResults(self, reference)?
            .map(|content| content.toBAMIndexContent().map(Cow::Owned))
            .transpose()
    }
    fn asCSIIndex(&mut self) -> Option<&mut CSIIndex<'input>> {
        Some(self)
    }
}

enum LoadedIndex<'a> {
    Cached(Box<CachingBAMFileIndex<'a>>),
    Disk(Box<DiskBasedBAMFileIndex<'a>>),
    Csi(Box<CSIIndex<'a>>),
}
impl<'a> LoadedIndex<'a> {
    fn as_index(&mut self) -> &mut (dyn BAMIndex + 'a) {
        match self {
            Self::Cached(index) => index.as_mut(),
            Self::Disk(index) => index.as_mut(),
            Self::Csi(index) => index.as_mut(),
        }
    }
}

/// Keep header parsing, decoding and query cursors independent of the
/// decompression policy. Only foreground virtual positions are observable.
enum BamInput<'a> {
    Sync(Box<BlockCompressedInputStream<'a>>),
    Async(Box<AsyncBlockCompressedInputStream>),
}
impl BamInput<'_> {
    fn seek(&mut self, position: i64) -> io::Result<()> {
        match self {
            Self::Sync(input) => input.seek(position),
            Self::Async(input) => input.seek(position),
        }
    }
    fn setCheckCrcs(&mut self, enabled: bool) {
        match self {
            Self::Sync(input) => input.setCheckCrcs(enabled),
            Self::Async(input) => input.setCheckCrcs(enabled),
        }
    }
    fn getFilePointer(&self) -> i64 {
        match self {
            Self::Sync(input) => input.getFilePointer(),
            Self::Async(input) => input.getFilePointer(),
        }
    }
    fn close(&mut self) -> io::Result<()> {
        match self {
            Self::Sync(input) => input.close(),
            Self::Async(input) => input.close(),
        }
    }
}
impl Read for BamInput<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Sync(input) => Read::read(input.as_mut(), bytes),
            Self::Async(input) => Read::read(input.as_mut(), bytes),
        }
    }
}

pub struct BAMFileReader<'a> {
    stream: BamInput<'a>,
    input_file_name: Option<String>,
    seekable: bool,
    first: i64,
    header: Option<Arc<SAMFileHeader>>,
    index_file: Option<PathBuf>,
    index_stream: Option<IndexStream<'a>>,
    index: Option<LoadedIndex<'a>>,
    cache: bool,
    map: bool,
    eager: bool,
    pub(super) decode_workers: usize,
    pub(super) packed_serial_scan: bool,
    pub(super) text_inflate: bool,
    pub(super) packed_interval_queries: bool,
    pub(super) inflate_workers: usize,
    stringency: ValidationStringency,
    factory: Factory,
    source: Option<Source>,
}

impl<'a> BAMFileReader<'a> {
    pub fn new(path: impl AsRef<Path>) -> Result<Self> {
        Self::withOptions(
            path,
            None,
            false,
            ValidationStringency::DEFAULT_STRINGENCY,
            Arc::new(DefaultSAMRecordFactory::new()),
            BlockGunzipper::getDefaultInflaterFactory(),
        )
    }
    pub fn withOptions(
        path: impl AsRef<Path>,
        index: Option<&Path>,
        eagerDecode: bool,
        stringency: ValidationStringency,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        Self::withAsyncOptions(
            path,
            index,
            eagerDecode,
            false,
            stringency,
            factory,
            inflater,
        )
    }
    /// The file constructor with an explicit HTSJDK asynchronous I/O switch.
    pub(crate) fn withAsyncOptions(
        path: impl AsRef<Path>,
        index: Option<&Path>,
        eagerDecode: bool,
        useAsynchronousIO: bool,
        stringency: impl Into<Option<ValidationStringency>>,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        let path = path.as_ref();
        let stream = if useAsynchronousIO {
            BamInput::Async(Box::new(
                AsyncBlockCompressedInputStream::fromFileWithInflaterFactory(path, inflater)?,
            ))
        } else {
            BamInput::Sync(Box::new(
                BlockCompressedInputStream::fromFileWithInflaterFactory(path, inflater)?,
            ))
        };
        let index = index
            .map(Path::to_owned)
            .or_else(|| SamFiles::findIndex(path));
        let name = std::path::absolute(path)?;
        let mut reader = Self::fromCompressed(
            stream,
            true,
            index,
            eagerDecode,
            stringency,
            factory,
            Some(&name.to_string_lossy()),
        )?;
        // Only the File constructor supplies a diagnostic name to the record
        // codec. A SeekableStream source is used solely for header errors.
        reader.input_file_name = Some(name.to_string_lossy().into_owned());
        if let Some(idx) = reader.index_file.as_ref() {
            if let (Ok(file_time), Ok(index_time)) = (
                path.metadata().and_then(|m| m.modified()),
                idx.metadata().and_then(|m| m.modified()),
            ) {
                if file_time
                    .duration_since(index_time)
                    .is_ok_and(|age| age > Duration::from_secs(5))
                {
                    eprintln!(
                        "WARNING: BAM index file {} is older than BAM {}",
                        std::path::absolute(idx)?.display(),
                        name.display()
                    );
                }
            }
        }
        Ok(reader)
    }
    pub fn fromInputStream(
        stream: impl Read + 'a,
        index: Option<&Path>,
        eagerDecode: bool,
        stringency: impl Into<Option<ValidationStringency>>,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        Self::fromCompressed(
            BamInput::Sync(Box::new(BlockCompressedInputStream::withInflaterFactory(
                stream, inflater,
            ))),
            false,
            index.map(Path::to_owned),
            eagerDecode,
            stringency,
            factory,
            None,
        )
    }
    pub fn fromSeekable(
        stream: impl SeekableStream + 'a,
        index: Option<&Path>,
        eagerDecode: bool,
        stringency: ValidationStringency,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        let name = stream.getSource().map(str::to_owned);
        Self::fromCompressed(
            BamInput::Sync(Box::new(
                BlockCompressedInputStream::fromSeekableWithInflaterFactory(stream, inflater),
            )),
            true,
            index.map(Path::to_owned),
            eagerDecode,
            stringency,
            factory,
            name.as_deref(),
        )
    }
    pub(crate) fn fromSeekableWithIndex(
        stream: impl SeekableStream + 'a,
        index: impl SeekableStream + 'a,
        eagerDecode: bool,
        stringency: ValidationStringency,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        let mut reader =
            Self::fromSeekable(stream, None, eagerDecode, stringency, factory, inflater)?;
        reader.index_stream = Some(Rc::new(RefCell::new(Box::new(index))));
        Ok(reader)
    }
    /// An owned, potentially nonseekable data source. For borrowed input
    /// the synchronous fromInputStream overload has no Send restriction.
    pub(crate) fn fromInputStreamWithAsyncIo(
        stream: impl Read + Send + 'static,
        index: Option<&Path>,
        eagerDecode: bool,
        useAsynchronousIO: bool,
        stringency: impl Into<Option<ValidationStringency>>,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        if !useAsynchronousIO {
            return Self::fromInputStream(
                stream,
                index,
                eagerDecode,
                stringency,
                factory,
                inflater,
            );
        }
        Self::fromCompressed(
            BamInput::Async(Box::new(
                AsyncBlockCompressedInputStream::withInflaterFactory(stream, inflater),
            )),
            false,
            index.map(Path::to_owned),
            eagerDecode,
            stringency,
            factory,
            None,
        )
    }
    pub(crate) fn fromSeekableWithAsyncIo(
        stream: impl SeekableStream + Send + 'static,
        index: Option<&Path>,
        eagerDecode: bool,
        useAsynchronousIO: bool,
        stringency: ValidationStringency,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        if !useAsynchronousIO {
            return Self::fromSeekable(stream, index, eagerDecode, stringency, factory, inflater);
        }
        let name = stream.getSource().map(str::to_owned);
        Self::fromCompressed(
            BamInput::Async(Box::new(
                AsyncBlockCompressedInputStream::fromSeekableWithInflaterFactory(stream, inflater),
            )),
            true,
            index.map(Path::to_owned),
            eagerDecode,
            stringency,
            factory,
            name.as_deref(),
        )
    }
    /// The index is never read by the decompression worker and may borrow
    /// data even when the BAM source is read asynchronously.
    pub(crate) fn fromSeekableWithIndexAndAsyncIo(
        stream: impl SeekableStream + Send + 'static,
        index: impl SeekableStream + 'a,
        eagerDecode: bool,
        useAsynchronousIO: bool,
        stringency: ValidationStringency,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        let mut reader = Self::fromSeekableWithAsyncIo(
            stream,
            None,
            eagerDecode,
            useAsynchronousIO,
            stringency,
            factory,
            inflater,
        )?;
        reader.index_stream = Some(Rc::new(RefCell::new(Box::new(index))));
        Ok(reader)
    }
    pub fn isAsynchronous(&self) -> bool {
        matches!(self.stream, BamInput::Async(_))
    }
    fn fromCompressed(
        mut stream: BamInput<'a>,
        seekable: bool,
        index_file: Option<PathBuf>,
        eager: bool,
        stringency: impl Into<Option<ValidationStringency>>,
        factory: Factory,
        name: Option<&str>,
    ) -> Result<Self> {
        let (header, stringency) = Self::readHeaderWithPolicy(
            &mut BinaryCodec::fromInputStream(&mut stream),
            stringency.into(),
            name,
        )?;
        let first = if seekable { stream.getFilePointer() } else { 0 };
        Ok(Self {
            stream,
            input_file_name: None,
            seekable,
            first,
            header: Some(Arc::new(header)),
            index_file,
            index_stream: None,
            index: None,
            cache: false,
            map: true,
            decode_workers: 0,
            packed_serial_scan: false,
            text_inflate: false,
            packed_interval_queries: false,
            inflate_workers: 0,
            eager,
            stringency,
            factory,
            source: None,
        })
    }
    pub(crate) fn findVirtualOffsetOfFirstRecord(path: impl AsRef<Path>) -> Result<i64> {
        let mut reader = Self::withOptions(
            path,
            None,
            false,
            ValidationStringency::SILENT,
            Arc::new(DefaultSAMRecordFactory::new()),
            BlockGunzipper::getDefaultInflaterFactory(),
        )?;
        let offset = reader.first;
        reader.close()?;
        Ok(offset)
    }
    /// The borrowed input remains open and may be repositioned by the caller.
    pub(crate) fn findVirtualOffsetOfFirstRecordInStream(
        stream: &mut dyn SeekableStream,
    ) -> Result<i64> {
        let source = stream.getSource().map(str::to_owned);
        let mut compressed = BlockCompressedInputStream::fromSeekable(stream);
        Self::readHeader(
            &mut BinaryCodec::fromInputStream(&mut compressed),
            ValidationStringency::SILENT,
            source.as_deref(),
        )?;
        Ok(compressed.getFilePointer())
    }
    pub fn readHeader(
        stream: &mut BinaryCodec<'_>,
        stringency: ValidationStringency,
        source: Option<&str>,
    ) -> Result<SAMFileHeader> {
        Self::readHeaderWithPolicy(stream, Some(stringency), source).map(|(header, _)| header)
    }
    // Header bytes precede the codec's stringency check. A missing policy
    // must not mask earlier input or BAM framing errors.
    fn readHeaderWithPolicy(
        stream: &mut BinaryCodec<'_>,
        stringency: Option<ValidationStringency>,
        source: Option<&str>,
    ) -> Result<(SAMFileHeader, ValidationStringency)> {
        let mut magic = [0; 4];
        stream.readBytes(&mut magic)?;
        if magic != BAMFileConstants::BAM_MAGIC {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "Invalid BAM file header").into(),
            );
        }
        let length = stream.readInt()?;
        let text = stream.readString(length)?;
        let mut codec = SAMTextHeaderCodec::new();
        codec
            .setValidationStringency(stringency)
            .map_err(|s| Error::IllegalArgument(s.into()))?;
        let mut header = codec.decode(&mut BufferedLineReader::fromString(&text), source)?;
        let count = stream.readInt()?;
        let source = source.unwrap_or("null");
        let dict = header.getSequenceDictionary();
        if dict.isEmpty() {
            if count < 0 {
                return Err(Error::IllegalArgument(format!("Illegal Capacity: {count}")));
            }
            let mut records = Vec::new();
            for _ in 0..count {
                records.push(Self::readSequenceRecord(stream, source)?);
            }
            header.setSequenceDictionary(
                SAMSequenceDictionary::fromSequences(records).map_err(Error::IllegalArgument)?,
            );
        } else {
            if dict.size() != count {
                return Err(Error::Format(format!(
                    "Number of sequences in text header ({}) != number of sequences in binary header ({count}) for file {source}",
                    dict.size()
                )));
            }
            for (i, text) in dict.getSequences().iter().enumerate() {
                let binary = Self::readSequenceRecord(stream, source)?;
                if text.getSequenceName() != binary.getSequenceName() {
                    return Err(Error::Format(format!(
                        "For sequence {i}, text and binary have different names in file {source}"
                    )));
                }
                if text.getSequenceLength() != binary.getSequenceLength() {
                    return Err(Error::Format(format!(
                        "For sequence {i}, text and binary have different lengths in file {source}"
                    )));
                }
            }
        }
        Ok((header, codec.validationStringency()))
    }
    fn readSequenceRecord(stream: &mut BinaryCodec<'_>, source: &str) -> Result<SAMSequenceRecord> {
        let length = stream.readInt()?;
        if length <= 1 {
            return Err(Error::Format(format!(
                "Invalid BAM file header: missing sequence name in file {source}"
            )));
        }
        let name = stream.readString(length - 1)?;
        stream.readByte()?;
        let length = stream.readInt()?;
        SAMSequenceRecord::new(SAMSequenceRecord::truncateSequenceName(&name), length)
            .map_err(|e| Error::Sam(e.to_string()))
    }
    /// Attach a caller-owned reader identity and the exact virtual span to each record.
    pub(crate) fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool) {
        self.source = if enabled { reader } else { None };
    }
    pub fn enableIndexCaching(&mut self, enabled: bool) -> Result<()> {
        if self.index.is_some() {
            return Err(Error::Sam(
                "Unable to turn on index caching; index file has already been loaded.".into(),
            ));
        }
        self.cache = enabled;
        Ok(())
    }
    pub fn enableIndexMemoryMapping(&mut self, enabled: bool) -> Result<()> {
        if self.index.is_some() {
            return Err(Error::Sam(
                "Unable to change index memory mapping; index file has already been loaded.".into(),
            ));
        }
        self.map = enabled;
        Ok(())
    }
    pub(crate) fn enableCrcChecking(&mut self, enabled: bool) {
        self.stream.setCheckCrcs(enabled);
    }
    pub(crate) fn setSAMRecordFactory(&mut self, factory: Factory) {
        self.factory = factory;
    }
    pub fn r#type(&mut self) -> Result<BAMReaderType> {
        if self.index_file.is_some() && self.getIndexType()? == Some(BAMIndexType::CSI) {
            Ok(BAMReaderType::BAM_CSI_TYPE)
        } else {
            Ok(BAMReaderType::BAM_TYPE)
        }
    }
    pub fn isQueryable(&self) -> bool {
        self.hasIndex()
    }
    pub fn hasIndex(&self) -> bool {
        self.seekable && (self.index_file.is_some() || self.index_stream.is_some())
    }
    pub fn getIndexType(&mut self) -> Result<Option<BAMIndexType>> {
        if let Some(path) = self.index_file.as_ref() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let suffix = name.to_ascii_lowercase();
            if suffix.ends_with(FileExtensions::BAI_INDEX) {
                return Ok(Some(BAMIndexType::BAI));
            }
            if suffix.ends_with(FileExtensions::CSI) {
                return Ok(Some(BAMIndexType::CSI));
            }
            return Err(Error::Format(format!(
                "Unknown BAM index file type: {name}"
            )));
        }
        if let Some(stream) = &self.index_stream {
            let mut stream = stream.borrow_mut();
            let kind =
                SamIndexes::getSAMIndexTypeFromStream(&mut **stream).map_err(io::Error::other)?;
            return match kind {
                Some(SamIndexes::BAI) => Ok(Some(BAMIndexType::BAI)),
                Some(SamIndexes::CSI) => Ok(Some(BAMIndexType::CSI)),
                _ => Err(Error::Format(format!(
                    "Unknown BAM index file type: {} in {}",
                    kind.map_or("null", SamIndexes::name),
                    stream.getSource().unwrap_or("null")
                ))),
            };
        }
        Ok(None)
    }
    fn load_index(&mut self) -> Result<&mut LoadedIndex<'a>> {
        if !self.hasIndex() {
            return Err(Error::Sam(
                "No index is available for this BAM file.".into(),
            ));
        }
        if self.index.is_none() {
            let csi = self.getIndexType()? == Some(BAMIndexType::CSI);
            // Java checks the type first, then accesses the header before
            // opening the index. close clears the header, not the resource.
            let header = self.header.as_ref().ok_or_else(|| {
                SAMRecordError::NullPointer(
                    r#"Cannot invoke "htsjdk.samtools.SAMFileHeader.getSequenceDictionary()" because the return value of "htsjdk.samtools.BAMFileReader.getFileHeader()" is null"#.into(),
                )
            })?;
            let dictionary = Some(header.getSequenceDictionary());
            let index = if let Some(path) = &self.index_file {
                if csi {
                    LoadedIndex::Csi(Box::new(CSIIndex::withMemoryMapping(
                        path, dictionary, self.map,
                    )?))
                } else if self.cache {
                    LoadedIndex::Cached(Box::new(CachingBAMFileIndex::withMemoryMapping(
                        path, dictionary, self.map,
                    )?))
                } else {
                    LoadedIndex::Disk(Box::new(DiskBasedBAMFileIndex::withMemoryMapping(
                        path, dictionary, self.map,
                    )?))
                }
            } else {
                let shared = self
                    .index_stream
                    .as_ref()
                    .ok_or_else(|| Error::Sam("No index is available for this BAM file.".into()))?;
                let stream = IndexHandle {
                    source: shared.borrow().getSource().map(str::to_owned),
                    stream: shared.clone(),
                    mark: None,
                };
                if csi {
                    LoadedIndex::Csi(Box::new(CSIIndex::fromSeekable(stream, dictionary)?))
                } else {
                    LoadedIndex::Cached(Box::new(CachingBAMFileIndex::fromSeekable(
                        stream, dictionary,
                    )?))
                }
            };
            self.index = Some(index);
        }
        self.index
            .as_mut()
            .ok_or_else(|| Error::Sam("No index is available for this BAM file.".into()))
    }
    pub fn getIndex(&mut self) -> Result<&mut (dyn BAMIndex + 'a)> {
        Ok(self.load_index()?.as_index())
    }
    // Statistics also work for an uncached, disk-backed BAI. Do not
    // switch caching policy or replace a previously opened index.
    pub(super) fn indexReferenceCount(&mut self) -> Result<i32> {
        Ok(match self.load_index()? {
            LoadedIndex::Cached(index) => index.getNumberOfReferences()?,
            LoadedIndex::Disk(index) => index.getNumberOfReferences()?,
            LoadedIndex::Csi(index) => CSIIndex::getNumberOfReferences(index),
        })
    }
    pub(super) fn indexNoCoordinateCount(&mut self) -> Result<Option<i64>> {
        Ok(match self.load_index()? {
            LoadedIndex::Cached(index) => index.getNoCoordinateCount()?,
            LoadedIndex::Disk(index) => index.getNoCoordinateCount()?,
            LoadedIndex::Csi(index) => index.getNoCoordinateCount()?,
        })
    }
    pub(crate) fn hasBrowseableIndex(&mut self) -> Result<bool> {
        Ok(self.hasIndex() && !matches!(self.load_index()?, LoadedIndex::Disk(_)))
    }
    pub fn getBrowseableIndex(&mut self) -> Result<&mut (dyn BAMReaderIndex<'a> + 'a)> {
        match self.load_index()? {
            LoadedIndex::Cached(index) => Ok(index.as_mut()),
            LoadedIndex::Csi(index) => Ok(index.as_mut()),
            LoadedIndex::Disk(_) => Err(Error::Sam(
                "Cannot return index: index created by BAM is not browseable.".into(),
            )),
        }
    }
    pub fn setEagerDecode(&mut self, desired: bool) {
        self.eager = desired;
    }
    pub fn close(&mut self) -> Result<()> {
        self.stream.close()?;
        if let Some(index) = self.index.as_mut() {
            index.as_index().close()?;
        }
        self.header = None;
        self.index = None;
        Ok(())
    }
    pub(crate) fn sharedFileHeader(&self) -> Option<Arc<SAMFileHeader>> {
        self.header.clone()
    }
    pub fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.header.as_deref()
    }
    pub fn setValidationStringency(&mut self, policy: ValidationStringency) {
        self.stringency = policy;
    }
    pub fn getValidationStringency(&self) -> ValidationStringency {
        self.stringency
    }
    fn open_header(&self) -> Result<&SAMFileHeader> {
        self.getFileHeader()
            .ok_or_else(|| Error::IllegalState("File reader is closed".into()))
    }
    fn query_header(&self) -> Result<&SAMFileHeader> {
        let header = self.open_header()?;
        if !self.seekable {
            return Err(Error::Unsupported(
                "Cannot query stream-based BAM file".into(),
            ));
        }
        Ok(header)
    }
    pub fn getIterator(&mut self) -> Result<BAMFileIterator<'_, 'a>> {
        self.full_iterator(false)
    }
    pub(super) fn can_scan_lengths(&self) -> bool {
        self.seekable
            && self.input_file_name.is_some()
            && self.stringency == ValidationStringency::SILENT
            && !self.eager
            && self.source.is_none()
            && self.decode_workers == 0
            && self.inflate_workers == 0
            && matches!(self.stream, BamInput::Sync(_))
            && self.factory.supports_length_projection()
    }
    pub(super) fn full_iterator(&mut self, final_tags: bool) -> Result<BAMFileIterator<'_, 'a>> {
        self.full_traversal(if final_tags {
            TagTraversal::Final
        } else {
            TagTraversal::Normal
        })
    }
    pub(super) fn coordinate_sort_iterator(&mut self) -> Result<BAMFileIterator<'_, 'a>> {
        self.full_traversal(TagTraversal::CoordinateSort)
    }
    fn full_traversal(&mut self, traversal: TagTraversal) -> Result<BAMFileIterator<'_, 'a>> {
        self.open_header()?;
        if self.seekable {
            self.stream.seek(self.first)?;
        }
        BAMFileIterator::with_tag_policy(self, None, None, false, traversal)
    }
    pub fn getIteratorForSpan(&mut self, span: &BAMFileSpan) -> Result<BAMFileIterator<'_, 'a>> {
        self.open_header()?;
        BAMFileIterator::new(
            self,
            Some(span.toCoordinateArray().unwrap_or_default()),
            None,
            false,
        )
    }
    pub fn getFilePointerSpanningReads(&self) -> BAMFileSpan {
        BAMFileSpan::fromChunk(Chunk::new(self.first, i64::MAX))
    }
    pub fn querySequence(
        &mut self,
        sequence: &str,
        start: i32,
        end: i32,
        contained: bool,
    ) -> Result<BAMFileIterator<'_, 'a>> {
        let referenceIndex = self.query_header()?.getSequenceIndex(sequence);
        if referenceIndex == -1 {
            return BAMFileIterator::empty(self);
        }
        self.query(
            &[QueryInterval {
                referenceIndex,
                start,
                end,
            }],
            contained,
        )
    }
    pub fn query(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
    ) -> Result<BAMFileIterator<'_, 'a>> {
        self.query_header()?;
        QueryInterval::assertIntervalsOptimized(intervals).map_err(Error::IllegalArgument)?;
        let span = Self::getFileSpan(intervals, self.getIndex()?)?;
        let pointers = span.and_then(|s| s.toCoordinateArray()).unwrap_or_default();
        BAMFileIterator::new(
            self,
            Some(pointers),
            Some(Box::new(BAMQueryMultipleIntervalsIteratorFilter::new(
                intervals, contained,
            ))),
            false,
        )
    }
    pub fn queryAlignmentStart(
        &mut self,
        sequence: &str,
        start: i32,
    ) -> Result<BAMFileIterator<'_, 'a>> {
        let reference = self.query_header()?.getSequenceIndex(sequence);
        if reference == -1 {
            return BAMFileIterator::empty(self);
        }
        let span = self.getIndex()?.getSpanOverlapping(reference, start, 0)?;
        let pointers = span.and_then(|s| s.toCoordinateArray()).unwrap_or_default();
        BAMFileIterator::new(
            self,
            Some(pointers),
            Some(Box::new(BAMStartingAtIteratorFilter::new(reference, start))),
            false,
        )
    }
    pub fn queryUnmapped(&mut self) -> Result<BAMFileIterator<'_, 'a>> {
        self.query_header()?;
        let start = self.getIndex()?.getStartOfLastLinearBin()?;
        self.stream
            .seek(if start == -1 { self.first } else { start })?;
        let mut it = BAMFileIterator::new(self, None, None, false)?;
        // HTSJDK skips only the leading placed records. Once it reaches the
        // first unplaced record, all remaining records are returned.
        while let Some(record) = it.next.as_ref() {
            if record.getReferenceIndex()? == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
                break;
            }
            it.advance_input()?;
        }
        Ok(it)
    }
    pub fn getFileSpan(
        intervals: &[QueryInterval],
        index: &mut dyn BAMIndex,
    ) -> Result<Option<BAMFileSpan>> {
        if intervals.is_empty() {
            return Ok(None);
        }
        let mut spans = Vec::with_capacity(intervals.len());
        for interval in intervals {
            spans.push(index.getSpanOverlapping(
                interval.referenceIndex,
                interval.start,
                interval.end,
            )?);
        }
        Ok(Some(BAMFileSpan::merge(&mut spans)))
    }
    pub fn createIndexIterator(
        &mut self,
        intervals: &[QueryInterval],
        contained: bool,
        filePointers: Option<&[i64]>,
    ) -> Result<BAMFileIterator<'_, 'a>> {
        QueryInterval::assertIntervalsOptimized(intervals).map_err(Error::IllegalArgument)?;
        // The raw-pointer overload skips the normal query guard. It
        // constructs BAMFileIterator directly and binds the codec input.
        // Here javac passes the enclosing BAMFileReader as parameter 1.
        if self.header.is_none() {
            return Err(SAMRecordError::NullPointer(
                r#"Cannot invoke "htsjdk.samtools.util.BinaryCodec.getInputStream()" because "<parameter1>.mStream" is null"#.into(),
            ).into());
        }
        BAMFileIterator::new(
            self,
            Some(filePointers.unwrap_or_default().to_vec()),
            Some(Box::new(BAMQueryMultipleIntervalsIteratorFilter::new(
                intervals, contained,
            ))),
            false,
        )
    }
    pub fn getVirtualFilePointer(&self) -> i64 {
        self.stream.getFilePointer()
    }
}

// A full, single-use BAM scan can frame complete records on the reader
// and materialize them on independent workers. Split records use the normal
// codec on the reader so truncation, EOF and filename errors stay unchanged.
// Each lane owns at most one batch and returns it in submission order.
type Decoded = std::result::Result<BAMRecord, BAMRecordError>;
struct Batch {
    frames: Vec<(Vec<u8>, Option<BAMRecord>)>,
    records: usize,
}
struct DecodeLane {
    send: std::sync::mpsc::Sender<Batch>,
    receive: std::sync::mpsc::Receiver<Vec<Decoded>>,
    worker: std::thread::JoinHandle<()>,
}
struct DecodeQueue {
    lanes: Vec<DecodeLane>,
    next: usize,
    count: usize,
    ready: std::vec::IntoIter<Decoded>,
    ended: bool,
    error: Option<BAMRecordError>,
}
impl Drop for DecodeQueue {
    fn drop(&mut self) {
        for DecodeLane {
            send,
            receive,
            worker,
        } in self.lanes.drain(..)
        {
            drop(send);
            drop(receive);
            let _ = worker.join();
        }
    }
}
impl DecodeQueue {
    fn new(
        n: usize,
        header: &Option<Arc<SAMFileHeader>>,
        factory: &Factory,
        eager: bool,
    ) -> Option<Box<Self>> {
        let mut queue = Self {
            lanes: Vec::new(),
            next: 0,
            count: 0,
            ready: Vec::new().into_iter(),
            ended: false,
            error: None,
        };
        for i in 0..n {
            let (send, input) = std::sync::mpsc::channel::<Batch>();
            let (result, receive) = std::sync::mpsc::channel();
            let (header, factory) = (header.clone(), factory.clone());
            let worker = std::thread::Builder::new()
                .name(format!("bam-decode-{i}"))
                .spawn(move || {
                    let codec = BAMRecordCodec::withFactory(header, factory);
                    while let Ok(batch) = input.recv() {
                        // Framing already counted each complete row. Size this large
                        // allocation once, even for unusually short records.
                        let mut rows = Vec::with_capacity(batch.records);
                        for (frames, split) in batch.frames {
                            let mut bytes = frames.as_slice();
                            while !bytes.is_empty() {
                                let (fixed, variable, rest) = BAMRecordCodec::checked_frame(bytes)
                                    .expect("preframed BAM record");
                                let row = codec.decode_fields(fixed, variable);
                                rows.push(Self::prepare(row, eager));
                                bytes = rest;
                            }
                            if let Some(row) = split {
                                rows.push(Self::prepare(Ok(row), eager))
                            }
                        }
                        debug_assert_eq!(rows.len(), batch.records);
                        if result.send(rows).is_err() {
                            break;
                        }
                    }
                })
                .ok()?;
            queue.lanes.push(DecodeLane {
                send,
                receive,
                worker,
            });
        }
        Some(Box::new(queue))
    }
    fn prepare(row: Decoded, eager: bool) -> Decoded {
        let mut r = row?;
        r.setValidationStringency(ValidationStringency::SILENT);
        // Keep eager validation at lookahead time. Complete independent
        // fields may remain packed for the read-only first pass.
        if eager && !r.can_defer_fields(true)? {
            r.eagerDecode()?;
        }
        Ok(r)
    }
    fn fill(
        &mut self,
        stream: &mut BlockCompressedInputStream<'_>,
        codec: &BAMRecordCodec<'_>,
        filename: Option<&str>,
    ) -> Result<()> {
        while !self.ended && self.count < self.lanes.len() {
            let blocks = if self.lanes.len() >= 8 { 1 } else { 4 };
            let mut chunks = Vec::with_capacity(blocks);
            let mut records = 0usize;
            for _ in 0..blocks {
                let bytes = stream
                    .takeBuffered(|remaining| {
                        let mut tail = remaining;
                        while let Some((_, _, rest)) = BAMRecordCodec::checked_frame(tail) {
                            records += 1;
                            tail = rest;
                        }
                        let n = remaining.len() - tail.len();
                        Some((n, remaining[..n].to_vec()))
                    })
                    .unwrap_or_default();
                let split = match codec.decodeFromBGZF(stream, filename) {
                    Ok(Some(r)) => Some(r),
                    other => {
                        self.ended = true;
                        self.error = other.err();
                        None
                    }
                };
                if !bytes.is_empty() || split.is_some() {
                    records += usize::from(split.is_some());
                    chunks.push((bytes, split));
                }
                if self.ended {
                    break;
                }
            }
            if !chunks.is_empty() {
                let i = (self.next + self.count) % self.lanes.len();
                self.lanes[i]
                    .send
                    .send(Batch {
                        frames: chunks,
                        records,
                    })
                    .map_err(|_| Error::IllegalState("BAM worker disconnected".into()))?;
                self.count += 1;
            }
        }
        Ok(())
    }
    fn read(
        &mut self,
        stream: &mut BlockCompressedInputStream<'_>,
        codec: &BAMRecordCodec<'_>,
        filename: Option<&str>,
    ) -> Result<Option<BAMRecord>> {
        if self.ready.len() == 0 {
            self.fill(stream, codec, filename)?;
            if self.count == 0 {
                return self.error.take().map_or(Ok(None), |e| Err(e.into()));
            }
            self.ready = self.lanes[self.next]
                .receive
                .recv()
                .map_err(|_| Error::IllegalState("BAM worker disconnected".into()))?
                .into_iter();
            self.next = (self.next + 1) % self.lanes.len();
            self.count -= 1;
        }
        self.ready.next().transpose().map_err(Into::into)
    }
}

// Keep decoded fallbacks on the stack. Most rows are projected, and a
// cross-block or unusual row need not allocate a second record wrapper.
#[allow(clippy::large_enum_variant)]
pub(super) enum IndexFrame {
    Decoded(BAMRecord),
    Projected(super::BAMIndexInput),
}

// Keep the packed tag proof local to a private traversal. A normal
// reader must still expose the original eager attribute-sharing behavior.
enum TagTraversal {
    Normal,
    Final,
    CoordinateSort,
}

/// Native iterator over a reader. Filtered iteration retains the underlying
/// iterator's one-record lookahead so observed stream positions match HTSJDK.
pub struct BAMFileIterator<'reader, 'input> {
    reader: &'reader mut BAMFileReader<'input>,
    codec: BAMRecordCodec<'static>,
    pointers: Option<std::vec::IntoIter<i64>>,
    limit: i64,
    filter: Option<Box<dyn BAMIteratorFilter>>,
    next: Option<BAMRecord>,
    underlying: Option<BAMRecord>,
    underlying_chunk: Option<Chunk>,
    deferred_eager: bool,
    final_tags: bool,
    decode_queue: Option<Box<DecodeQueue>>,
    ordinal: i64,
    empty: bool,
    closed: bool,
}
// One private iterator can encounter identical scalar tables on adjacent
// records. Reuse only a complete byte match, including the types, terminators
// and order. The caller still validates the group against the current header.
#[derive(Default)]
pub(super) struct ReadEndTags {
    table: Vec<u8>,
    group: String,
    cached_program: Option<Box<str>>,
    pub(super) fragments: bool,
    pub(super) checked_mark_pairs: bool,
    pub(super) checked_mark_programs: bool,
    pub(super) mark_inflate: bool,
    pub(super) capture_program: bool,
    pub(super) score_reference_span: bool,
    pub(super) pending_program: Option<Box<str>>,
}

impl ReadEndTags {
    fn read_group<'a>(
        &'a mut self,
        tags: &'a [u8],
        width: usize,
    ) -> Option<(&'a str, Option<&'a str>)> {
        if !tags.is_empty() && self.table == tags {
            if self.cached_program.is_some() && !self.capture_program {
                return None;
            }
            return Some((&self.group, self.cached_program.as_deref()));
        }
        let (Some(group), program) = super::BinaryTagCodec::scalar_ids(tags)? else {
            return None;
        };
        let (group, program) = if program.is_some() {
            if !self.capture_program {
                return None;
            }
            BAMFileIterator::fragment_ids(tags, width, true)?
        } else {
            (group, None)
        };
        // Store only the last short table. Exact equality reuses both IDs,
        // including the distinction between an empty and an absent PG.
        if tags.len() <= 256 {
            self.table.clear();
            self.table.extend_from_slice(tags);
            if self.group != group {
                group.clone_into(&mut self.group);
            }
            if self.cached_program.as_deref() != program {
                self.cached_program = program.map(Box::from);
            }
        }
        Some((group, program))
    }
}

// A quality-only observer consumes every base in the original cycle order.
// A short clip or an internal indel cannot change that order. Require the
// exact read and reference spans and leave every other shape to the decoder.
fn quality_only_span(cigar: &[u8], length: i32) -> Option<i32> {
    let (ops, tail) = cigar.as_chunks::<4>();
    if !tail.is_empty() || !(2..=3).contains(&ops.len()) {
        return None;
    }
    let mut parts = [(0_u8, 0_i32); 3];
    for (part, word) in parts.iter_mut().zip(ops) {
        let word = u32::from_le_bytes(*word);
        let n = (word >> 4) as i32;
        if n == 0 {
            return None;
        }
        *part = ((word & 15) as u8, n);
    }
    // Three positive 28-bit lengths fit in an i32, including their sum.
    match &parts[..ops.len()] {
        [(4, a), (0, b)] if a + b == length => Some(*b),
        [(0, a), (4, b)] if a + b == length => Some(*a),
        [(0, a), (1, b), (0, c)] if a + b + c == length => Some(a + c),
        [(0, a), (2, b), (0, c)] if a + c == length => Some(a + b + c),
        _ => None,
    }
}

impl<'reader, 'input> BAMFileIterator<'reader, 'input> {
    fn empty(reader: &'reader mut BAMFileReader<'input>) -> Result<Self> {
        Self::new(reader, Some(Vec::new()), None, true)
    }
    fn new(
        reader: &'reader mut BAMFileReader<'input>,
        pointers: Option<Vec<i64>>,
        filter: Option<Box<dyn BAMIteratorFilter>>,
        empty: bool,
    ) -> Result<Self> {
        Self::with_tag_policy(reader, pointers, filter, empty, TagTraversal::Normal)
    }
    fn with_tag_policy(
        reader: &'reader mut BAMFileReader<'input>,
        pointers: Option<Vec<i64>>,
        filter: Option<Box<dyn BAMIteratorFilter>>,
        empty: bool,
        traversal: TagTraversal,
    ) -> Result<Self> {
        // This only permits the existing checked fast path. validateFields
        // still evaluates all LENIENT diagnostics, in their original order.
        // Unproven tags and unknown read groups use the ordinary decoder.
        let allow_proof = match traversal {
            TagTraversal::Normal => false,
            TagTraversal::Final => reader.stringency == ValidationStringency::STRICT,
            TagTraversal::CoordinateSort => reader.stringency != ValidationStringency::SILENT,
        };
        let final_tags = allow_proof
            && reader.input_file_name.is_some()
            && reader.seekable
            && !reader.eager
            && reader.source.is_none()
            && !empty
            && pointers.is_none()
            && filter.is_none()
            && reader.factory.supports_read_end_projection();
        let codec = BAMRecordCodec::withFactory(reader.header.clone(), reader.factory.clone());
        // Keep the frame and all record allocations on the consuming
        // thread. Only independent BGZF members cross a thread boundary.
        // Only a private, seekable coordinate pass opts into overlapping
        // inflation with validation. Both the iterator lookahead and record
        // validation remain on the caller thread, in file order.
        let sorted_scan = matches!(traversal, TagTraversal::CoordinateSort) && final_tags;
        if reader.inflate_workers > 0
            && !reader.text_inflate
            && (reader.stringency == ValidationStringency::SILENT || sorted_scan)
            && reader.input_file_name.is_some()
            && !empty
            && pointers.is_none()
            && filter.is_none()
            && reader.source.is_none()
        {
            if let BamInput::Sync(stream) = &mut reader.stream {
                stream.start_inflate(reader.inflate_workers);
            }
        }
        let decode_queue = if reader.decode_workers > 0
            && reader.stringency == ValidationStringency::SILENT
            && !empty
            && pointers.is_none()
            && filter.is_none()
            && reader.source.is_none()
            && matches!(reader.stream, BamInput::Sync(_))
        {
            DecodeQueue::new(
                reader.decode_workers,
                &reader.header,
                &reader.factory,
                reader.eager,
            )
        } else {
            None
        };
        let mut it = Self {
            decode_queue,
            reader,
            codec,
            pointers: pointers.map(Vec::into_iter),
            limit: -1,
            filter,
            next: None,
            underlying: None,
            underlying_chunk: None,
            deferred_eager: false,
            final_tags,
            ordinal: 0,
            empty,
            closed: false,
        };
        if it.filter.is_some() {
            it.advance_input()?;
        }
        it.advance()?;
        // A disposable text pass accepts the first record synchronously.
        // Only independent BGZF members enter the existing ordered queue.
        // SAM validation and traversal errors stay on the consuming thread.
        if it.reader.text_inflate
            && it.reader.inflate_workers > 0
            && it.reader.packed_serial_scan
            && it.reader.decode_workers == 0
            && !it.reader.eager
            && !it.final_tags
            && matches!(
                it.reader.stringency,
                ValidationStringency::STRICT | ValidationStringency::SILENT
            )
            && it.reader.input_file_name.is_some()
            && it.reader.source.is_none()
            && it.pointers.is_none()
            && it.filter.is_none()
            && !it.empty
            && it.next.is_some()
            && it.reader.factory.supports_read_end_projection()
        {
            if let BamInput::Sync(stream) = &mut it.reader.stream {
                stream.start_ordered_inflate(it.reader.inflate_workers);
            }
        }
        Ok(it)
    }
    fn project_index_alignment(&mut self, previous: i32) -> Option<super::BAMIndexInput> {
        let checked = self.reader.stringency != ValidationStringency::SILENT;
        let header = self.reader.header.as_deref()?;
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        let before = input.getFilePointer();
        let ((start, end), after) = input.takeBufferedWithPointer(|data| {
            let (fixed, variable, rest) = BAMRecordCodec::checked_frame(data)?;
            let int =
                |i: usize| i32::from_le_bytes([fixed[i], fixed[i + 1], fixed[i + 2], fixed[i + 3]]);
            // The first alignment of every reference uses the ordinary
            // decoder so index-writer errors retain the original read.
            if previous < 0 || int(0) != previous || fixed[14] & 4 != 0 {
                return None;
            }
            let count = usize::from(u16::from_le_bytes([fixed[12], fixed[13]]));
            let contig = header.getSequenceByIndex(previous)?;
            if int(20) != -1 && int(20) != previous {
                header.getSequenceByIndex(int(20))?;
            }
            let offset = int(4);
            let length = int(16);
            if offset < 0 || length <= 0 {
                return None;
            }
            let n = usize::from(fixed[8]);
            let name = variable.get(..n)?.strip_suffix(&[0])?;
            if name.is_empty() || !name.is_ascii() || name.contains(&0) {
                return None;
            }
            let len = length as usize;
            let limit = contig
                .getSequenceLength()
                .min(super::GenomicIndexUtil::BIN_GENOMIC_SPAN);
            let after_cigar = n + count * 4;
            // Keep the common single M check cheap. The coordinate scan
            // validates query length and excludes CG sentinels and unusual
            // operators. Only M and D count towards the reference span.
            let end = if count == 1 {
                let word = u32::from_le_bytes(*variable.get(n..)?.first_chunk::<4>()?);
                let end = offset.checked_add(length)?;
                if word & 15 != 0 || word >> 4 != length as u32 || end > limit {
                    return None;
                }
                end
            } else {
                let (_, span) = Self::project_cigar_coordinate(
                    variable.get(n..after_cigar)?,
                    len,
                    offset,
                    limit,
                    false,
                )?;
                offset.checked_add(span)?
            };
            let tags = variable.get(after_cigar + len.div_ceil(2) + len..)?;
            if checked {
                // The checked query spans exactly l_seq bases. Qualities
                // are absent or have the same length. MAPQ fits in one byte.
                // Mirror validateFields for the remaining checks. On any
                // uncertainty leave the cursor untouched so the decoder
                // reports the original failure or warning at its ordinal.
                let flags = u16::from_le_bytes([fixed[14], fixed[15]]);
                if contig.getSequenceName()? == "*" || int(28) < -SAMRecord::MAX_INSERT_SIZE {
                    return None;
                }
                if flags & 1 == 0 {
                    if flags & 0xea != 0 || int(20) != -1 || int(24) != -1 {
                        return None;
                    }
                } else if int(20) != previous
                    || !(0..contig.getSequenceLength()).contains(&int(24))
                    || flags & 8 != 0
                    || !matches!(flags & 0xc0, 0x40 | 0x80)
                {
                    return None;
                }
                let (group, _) = super::BinaryTagCodec::scalar_ids(tags)?;
                if let Some(id) = group {
                    header.getReadGroup(id)?;
                }
            }
            Some((data.len() - rest.len(), (offset + 1, end)))
        })?;
        Some(super::BAMIndexInput::mapped(
            previous,
            start,
            end,
            Chunk::new(before, after),
        ))
    }

    pub(super) fn index_records(
        self,
    ) -> impl Iterator<Item = Result<super::BAMIndexInput>> + 'reader + use<'reader, 'input> {
        self.index_frames().map(|frame| match frame? {
            IndexFrame::Projected(row) => Ok(row),
            IndexFrame::Decoded(row) => row
                .intoReaderRecord()
                .map(super::BAMIndexInput::full)
                .map_err(Error::from),
        })
    }

    // Both consumers need the same virtual offsets and lookahead, but
    // the streaming indexer only asks the fallback record for its CIGAR.
    pub(super) fn index_frames(
        mut self,
    ) -> impl Iterator<Item = Result<IndexFrame>> + 'reader + use<'reader, 'input> {
        let eligible = self.filter.is_none()
            && self.pointers.is_none()
            && self.decode_queue.is_none()
            && self.reader.source.is_some()
            && !self.reader.eager
            && if self.reader.stringency == ValidationStringency::SILENT {
                self.reader.factory.supports_read_end_projection()
            } else {
                self.reader.factory.supports_checked_index_projection()
            };
        // Only a private, single-pass reader opts into this queue. BGZF
        // members are consumed in order, before any lookahead advances.
        if eligible
            && self.reader.inflate_workers > 0
            && self.reader.seekable
            && self.reader.input_file_name.is_some()
            && self.next.is_some()
        {
            if let BamInput::Sync(input) = &mut self.reader.stream {
                input.start_inflate(self.reader.inflate_workers);
            }
        }
        let mut pending: Option<super::BAMIndexInput> = None;
        std::iter::from_fn(move || {
            if self.next.is_none() && pending.is_none() {
                return None;
            }
            // Preserve the reader's one-record lookahead. A failed read
            // does not consume the predecessor or emit its offsets.
            let reference = if eligible {
                pending
                    .as_ref()
                    .and_then(super::BAMIndexInput::reference)
                    .or_else(|| {
                        // A zero start does not advance the indexer's reference.
                        self.next
                            .as_ref()
                            .filter(|r| r.getAlignmentStart() > 0)?
                            .getReferenceIndex()
                            .ok()
                    })
            } else {
                None
            };
            let projected = reference.and_then(|r| self.project_index_alignment(r));
            let full = if projected.is_some() {
                self.ordinal = self.ordinal.wrapping_add(1);
                self.next.take()
            } else {
                match self.advance_input() {
                    Ok(row) => row,
                    Err(error) => return Some(Err(error)),
                }
            };
            if let Some(prev) = std::mem::replace(&mut pending, projected) {
                return Some(Ok(IndexFrame::Projected(prev)));
            }
            full.map(|row| Ok(IndexFrame::Decoded(row)))
        })
    }
    // Only S? M ([ID] M)* S? with positive lengths. Restrict the shortcut to
    // matching query lengths and in-bounds alignments. In particular no CG
    // sentinel or unusual operator can bypass the normal lookahead decoder.
    fn project_cigar_coordinate(
        cigar: &[u8],
        len: usize,
        pos: i32,
        limit: i32,
        reverse: bool,
    ) -> Option<(i32, i32)> {
        let (ops, rest) = cigar.as_chunks::<4>();
        if !rest.is_empty() || pos < 0 {
            return None;
        }
        let mut leading = 0;
        let mut trailing = 0;
        let mut query = 0usize;
        let mut end = pos;
        let mut need_match = true;
        for (i, &bytes) in ops.iter().enumerate() {
            let word = u32::from_le_bytes(bytes);
            let n = (word >> 4) as i32;
            if n == 0 {
                return None;
            }
            match word & 15 {
                0 if need_match => {
                    end = end.checked_add(n)?;
                    query += n as usize;
                    need_match = false;
                }
                1 if !need_match => {
                    query += n as usize;
                    need_match = true;
                }
                2 if !need_match => {
                    end = end.checked_add(n)?;
                    need_match = true;
                }
                4 if i == 0 => {
                    leading = n;
                    query += n as usize;
                }
                4 if i + 1 == ops.len() && !need_match => {
                    trailing = n;
                    query += n as usize;
                }
                _ => return None,
            }
        }
        if need_match || query != len || end > limit {
            return None;
        }
        // POS is zero-based in BAM. SAMRecord uses one-based inclusive ends.
        let coordinate = if reverse {
            end.checked_add(trailing)
        } else {
            pos.checked_add(1)?.checked_sub(leading)
        }?;
        // Only the M and D operations above consume reference positions.
        // Clipping affects the coordinate but never the duplicate score.
        Some((coordinate, end - pos))
    }

    // Check the complete table before using any field. An unusual type,
    // multiple keys, missing group or an unrequested program leaves the
    // original decoder in charge.
    fn fragment_ids(
        tags: &[u8],
        width: usize,
        capture_program: bool,
    ) -> Option<(&str, Option<&str>)> {
        let mut group = None;
        let mut program = None;
        super::BinaryTagCodec::scan_ascii_tags::<false>(tags, width, |key, value, _| {
            match key.to_le_bytes() {
                [b'P', b'G'] => {
                    if !capture_program {
                        return None;
                    }
                    program = Some(std::str::from_utf8(value?).ok()?);
                }
                [b'R', b'G'] => group = Some(value?),
                _ => {}
            }
            Some(())
        })?;
        let group = group?;
        if group.is_empty() {
            return None;
        }
        Some((std::str::from_utf8(group).ok()?, program))
    }

    // Peek only within an already decompressed block. A miss consumes
    // nothing, including on truncated, unusual or cross-block frames.
    fn project_read_end(
        &mut self,
        mut checked_tags: Option<&mut ReadEndTags>,
    ) -> Option<(super::CompactReadEnd, bool)> {
        let strict = self.reader.stringency == ValidationStringency::STRICT;
        let header = self.reader.header.as_deref()?;
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        input.takeBuffered(|data| {
            let (f, v, rest) = BAMRecordCodec::checked_frame(data)?;
            let flags = u16::from_le_bytes([f[14], f[15]]);
            let count = usize::from(u16::from_le_bytes([f[12], f[13]]));
            let int = |i: usize| i32::from_le_bytes([f[i], f[i + 1], f[i + 2], f[i + 3]]);
            let reference = int(0);
            if reference < 0
                || (count != 1 && !(checked_tags.is_some() && (2..=16).contains(&count)))
            {
                return None;
            }
            // Fragments must be primary, mapped and unpaired. Exclude any
            // mate fields, inconsistent flags and failed quality checks.
            let fragment = flags & 1 == 0;
            if fragment {
                if !checked_tags.as_ref().is_some_and(|t| t.fragments)
                    || flags & !0x410 != 0
                    || int(20) != -1
                    || int(24) != -1
                    || int(28) != 0
                {
                    return None;
                }
            } else if flags & 0xb0d != 1
                || !matches!(flags & 0xc0, 0x40 | 0x80)
                || int(20) != reference
            {
                return None;
            }
            let sequence = header.getSequenceByIndex(reference)?;
            let len = usize::try_from(int(16)).ok()?;
            let n = usize::from(f[8]);
            let name = v.get(..n)?.strip_suffix(&[0])?;
            if name.is_empty() || !name.is_ascii() || name.contains(&0) || len == 0 {
                return None;
            }
            // Only a complete single M on an in-bounds proper pair can
            // satisfy eager validation here. A failed proof consumes nothing.
            if strict {
                let limit = sequence.getSequenceLength();
                let contig = sequence.getSequenceName()?;
                if count != 1
                    || !matches!(flags & !0x400, 83 | 99 | 147 | 163)
                    || contig.is_empty()
                    || contig == "*"
                    || int(28) < -SAMRecord::MAX_INSERT_SIZE
                    || !(0..limit).contains(&int(24))
                    || int(4) < 0
                    || int(4).checked_add(int(16))? > limit
                    || name == b"*"
                    || !name.iter().all(|&c| c.is_ascii_graphic() && c != b'@')
                {
                    return None;
                }
            }
            let reverse = flags & 16 != 0;
            let after_cigar = n + 4 * count;
            let score_span = checked_tags
                .as_ref()
                .is_some_and(|t| t.score_reference_span);
            let (coordinate, span) = if count == 1 && !fragment && !score_span {
                let word = u32::from_le_bytes(*v.get(n..)?.first_chunk::<4>()?);
                if word & 15 != 0 || (word >> 4) as usize != len {
                    return None;
                }
                (
                    int(4).wrapping_add(if reverse { len as i32 } else { 1 }),
                    len as i32,
                )
            } else {
                Self::project_cigar_coordinate(
                    v.get(n..after_cigar)?,
                    len,
                    int(4),
                    sequence.getSequenceLength(),
                    reverse,
                )?
            };
            let (qual, tags) = v
                .get(after_cigar + len.div_ceil(2)..)?
                .split_at_checked(len)?;
            if qual.first() == Some(&255) {
                return None;
            }
            if fragment
                && (name == b"*"
                    || !name
                        .iter()
                        .all(|&c| (b'!'..=b'~').contains(&c) && c != b'@')
                    || qual.iter().copied().max()? > 93)
            {
                return None;
            }
            // The one-shot fragment reader can apply the complete table
            // check to primary pairs too. Large tables often have arrays
            // the ordinary short scalar projection cannot represent.
            let (group, program) = if strict {
                if tags.len() > 256 || qual.iter().copied().max()? > 93 {
                    return None;
                }
                // A complete scalar scan proves the PG type and boundaries.
                // Only the private program-aware pass can preserve that ID.
                let (Some(group), program) = super::BinaryTagCodec::scalar_ids(tags)? else {
                    return None;
                };
                if group.is_empty()
                    || (program.is_some()
                        && !checked_tags.as_ref().is_some_and(|t| {
                            t.checked_mark_pairs && t.capture_program && t.checked_mark_programs
                        }))
                {
                    return None;
                }
                (group, program)
            } else if fragment
                || (tags.len() > 256 && checked_tags.as_ref().is_some_and(|t| t.fragments))
            {
                let capture = checked_tags.as_ref().is_some_and(|t| t.capture_program);
                Self::fragment_ids(tags, len, capture)?
            } else if let Some(cache) = checked_tags.as_deref_mut() {
                cache.read_group(tags, len)?
            } else {
                let (Some(group), None) = super::BinaryTagCodec::scalar_ids(tags)? else {
                    return None;
                };
                (group, None)
            };
            let id = header.getReadGroup(group)?.getReadGroupId()?;
            if id != group {
                return None;
            }
            let mut key = String::with_capacity(id.len() + name.len());
            key.push_str(id);
            key.push_str(std::str::from_utf8(name).ok()?);
            // Both compact paths exclude QC failures and unmapped reads.
            // The first pass scores each end separately without a mate CIGAR.
            let score = if score_span {
                span.min(i32::from(i16::MAX / 2)) as i16
            } else {
                super::DuplicateScoringStrategy::sum_quality_score(qual)
            };
            if let Some(pg) = program {
                // Do not publish a PG for a failed projection. A Full row
                // always retains its original checked attributes.
                checked_tags?.pending_program = Some(Box::from(pg));
            }
            Some((
                data.len() - rest.len(),
                (
                    super::CompactReadEnd {
                        reference,
                        coordinate,
                        reverse,
                        first: flags & 64 != 0,
                        score,
                        key,
                        group_len: id.len(),
                    },
                    fragment,
                ),
            ))
        })
    }

    pub(super) fn advance_read_end(
        &mut self,
        pending: &mut Option<(super::CompactReadEnd, bool)>,
        checked_tags: Option<&mut ReadEndTags>,
    ) -> Result<Option<BAMRecord>> {
        if self.filter.is_some() || self.pointers.is_some() || !self.reader.packed_serial_scan {
            return self.nextRecord();
        }
        let strict = self.reader.stringency == ValidationStringency::STRICT
            && checked_tags.as_ref().is_some_and(|t| {
                t.checked_mark_pairs && t.capture_program && !t.score_reference_span
            })
            && self.reader.seekable
            && self.reader.input_file_name.is_some()
            && self.reader.decode_workers == 0
            && self.reader.inflate_workers == 0
            && self.reader.factory.supports_checked_index_projection();
        if !self.reader.eager
            || (self.reader.stringency != ValidationStringency::SILENT && !strict)
            || self.reader.source.is_some()
            || self.decode_queue.is_some()
            || !self.reader.factory.supports_read_end_projection()
            || self.reader.header.is_none()
            || !matches!(self.reader.stream, BamInput::Sync(_))
        {
            return self.advance_input();
        }
        // The initial eager lookahead is already complete. The optional
        // worker only inflates BGZF members. It cannot decode a record or
        // deliver a later error before the consuming thread reaches it.
        if strict
            && self.ordinal == 1
            && self.next.is_some()
            && checked_tags.as_ref().is_some_and(|t| t.mark_inflate)
        {
            if let BamInput::Sync(stream) = &mut self.reader.stream {
                stream.start_inflate(1);
            }
        }
        // Advance before exposing the predecessor. An invalid next record
        // must fail at exactly the same point as ordinary eager iteration.
        let extended = !strict && checked_tags.is_some();
        let mut previous = if let Some(projected) = self.project_read_end(checked_tags) {
            self.ordinal = self.ordinal.wrapping_add(1);
            *pending = Some(projected);
            self.next.take()
        } else {
            self.advance_for_read_end(extended)?
        };
        if extended {
            // The initial lookahead may predate the opt-in. A row already
            // checked during eager advancement retains its original offset.
            if let Some(row) = &mut previous {
                row.remember_read_end_group();
            }
        }
        Ok(previous)
    }

    // A single M with optional end soft clips consumes exactly the
    // stored sequence and at most that many reference bases. The caller
    // has already checked that even this upper bound fits the contig.
    // S-M, M-S and S-M-S cannot encode an extended CG sentinel.
    fn clipped_match_tail(data: &[u8], count: u16, length: u32) -> Option<&[u8]> {
        let (ops, tail) = data.split_at_checked(4 * usize::from(count))?;
        let shape = match count {
            2 if ops[0] & 15 == 0 => [0, 4, 0],
            2 | 3 => [4, 0, 4],
            _ => return None,
        };
        let mut bases = 0;
        for (bytes, expected) in ops.chunks_exact(4).zip(shape) {
            let word = u32::from_le_bytes(bytes.try_into().ok()?);
            if word & 15 != expected || word >> 4 == 0 {
                return None;
            }
            // At most three positive 28-bit lengths.
            bases += word >> 4;
        }
        (bases == length).then_some(tail)
    }

    // None falls back without consuming a record. Some(None) is EOF at
    // a member boundary and must retire the previous lookahead exactly once.
    // The visitor requires can_scan_lengths and an unbounded getIterator.
    fn project_read_length(&mut self, classify_missing: bool) -> Option<Option<(i32, i32, i32, bool)>> {
        let header = self.reader.header.as_deref()?;
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        if !input.prepare_bam_record(|| true) {
            return Some(None);
        }
        let projection = input.takeBuffered(|data| {
            let (fixed, variable, rest) = BAMRecordCodec::checked_frame(data)?;
            // Only the separate count projection accepts end soft clips.
            // Preserve the original one-M contract of try_read_lengths.
            let count = u16::from_le_bytes([fixed[12], fixed[13]]);
            if fixed[14] & 4 != 0
                || (count != 1 && !(classify_missing && matches!(count, 2 | 3)))
            {
                return None;
            }
            let int =
                |i: usize| i32::from_le_bytes([fixed[i], fixed[i + 1], fixed[i + 2], fixed[i + 3]]);
            let reference = int(0);
            if reference < 0 || int(20) != reference {
                return None;
            }
            let sequence = header.getSequenceByIndex(reference)?;
            let contig = sequence.getSequenceName()?;
            let start = int(4).checked_add(1)?;
            let length = int(16);
            if contig.is_empty()
                || contig == "*"
                || start <= 0
                || !(1..=0x0fff_ffff).contains(&length)
                || start.checked_add(length - 1)? > sequence.getSequenceLength()
            {
                return None;
            }
            let (name, variable) = variable.split_at_checked(usize::from(fixed[8]))?;
            if name.len() < 2 || name.last() != Some(&0) {
                return None;
            }
            let variable = if count == 1 {
                let (cigar, rest) = variable.split_first_chunk::<4>()?;
                if u32::from_le_bytes(*cigar) != (length as u32) << 4 {
                    return None;
                }
                rest
            } else {
                Self::clipped_match_tail(variable, count, length as u32)?
            };
            let len = length as usize;
            let (qualities, tags) = variable.get(len.div_ceil(2)..)?.split_at_checked(len)?;
            if qualities.first() == Some(&0xff) {
                return None;
            }
            // Parse the whole tag table even after a valid RG. A duplicate
            // key, CG sentinel, wrong tag type or truncated suffix falls back.
            let grouped = super::BinaryTagCodec::checked_scalar_group(tags)?;
            if !grouped && !classify_missing {
                return None;
            }
            Some((data.len() - rest.len(), (reference, start, length, grouped)))
        })?;
        self.ordinal = self.ordinal.wrapping_add(1);
        Some(Some(projection))
    }

    // As with advance_read_quality, the next record must be decoded before
    // the caller can observe its predecessor. The first row always came
    // through getIterator's original synchronous lookahead.
    pub(super) fn advance_read_length(
        &mut self,
        pending: &mut Option<(i32, i32, i32, bool)>,
        classify_missing: bool,
    ) -> Result<Option<BAMRecord>> {
        if let Some(projected) = self.project_read_length(classify_missing) {
            *pending = projected;
            Ok(self.next.take())
        } else {
            self.advance_input()
        }
    }

    // The previous projection lives in the visitor, leaving next empty.
    // Keep consecutive hits on a small return type. A miss must still load
    // and validate the successor before the visitor sees the previous row.
    pub(super) fn advance_after_read_length(&mut self, classify_missing: bool) -> Result<Option<(i32, i32, i32, bool)>> {
        debug_assert!(self.next.is_none());
        if let Some(projected) = self.project_read_length(classify_missing) {
            return Ok(projected);
        }
        let previous = self.advance_input()?;
        debug_assert!(previous.is_none());
        Ok(None)
    }

    // Name queries retain STRICT validation. Metrics opt in only under SILENT.
    // A miss consumes no bytes, so the ordinary reader owns all diagnostics.
    fn project_read_quality(
        &mut self,
        scan: super::sam_reader::QualityScan,
    ) -> Option<super::ReadQualityInput> {
        use super::sam_reader::QualityScan;
        let metrics = scan != QualityScan::Name;
        let stringency = if metrics {
            ValidationStringency::SILENT
        } else {
            ValidationStringency::STRICT
        };
        if !self.reader.packed_serial_scan
            || self.reader.eager
            || self.reader.stringency != stringency
            || self.reader.source.is_some()
            || self.decode_queue.is_some()
            || !self.reader.factory.supports_read_end_projection()
        {
            return None;
        }
        let header = self.reader.header.as_deref()?;
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        input.takeBuffered(|data| {
            let (f, v, rest) = BAMRecordCodec::checked_frame(data)?;
            let flags = u16::from_le_bytes([f[14], f[15]]);
            // Proper, primary, mapped pair with opposite strands, exactly
            // one end flag and no supplementary or QC flags. Quality
            // metrics also count duplicates, but retain the original flag.
            let inserts = matches!(
                scan,
                QualityScan::PicardInserts | QualityScan::ScalarInserts
            );
            let scalar_pair = matches!(
                scan,
                QualityScan::ScalarAlignment | QualityScan::ScalarInserts
            );
            let required = if metrics { flags & !0x400 } else { flags };
            let n_ops = usize::from(u16::from_le_bytes([f[12], f[13]]));
            if !matches!(required, 83 | 99 | 147 | 163)
                || (n_ops != 1
                    && (!(inserts
                        || matches!(
                            scan,
                            QualityScan::Metrics
                                | QualityScan::XtMetrics
                                | QualityScan::ScalarMetrics
                        ))
                        || !(2..=3).contains(&n_ops)))
            {
                return None;
            }
            let int = |i: usize| i32::from_le_bytes([f[i], f[i + 1], f[i + 2], f[i + 3]]);
            let reference = int(0);
            if reference < 0 || int(20) != reference || int(28) < -SAMRecord::MAX_INSERT_SIZE {
                return None;
            }
            // BAM positions are zero-based. Both start positions and the
            // alignment span must fit on the reference.
            let sequence = header.getSequenceByIndex(reference)?;
            let contig = sequence.getSequenceName()?;
            let limit = sequence.getSequenceLength();
            let length = int(16);
            if contig.is_empty()
                || contig == "*"
                || length <= 0
                || int(4) < 0
                || !(0..limit).contains(&int(24))
                || int(4).checked_add(length)? > limit
            {
                return None;
            }
            let n = usize::from(f[8]);
            let name = v.get(..n)?.strip_suffix(&[0])?;
            if name.is_empty() || !name.is_ascii() || name.contains(&0) {
                return None;
            }
            // Only insert-size consumers can substitute a checked span for
            // the sequence length. Alignment summaries still need every block.
            let mut insert_span = None;
            let cigar = v.get(n..n + n_ops * 4)?;
            if n_ops == 1 {
                let word = u32::from_le_bytes(*cigar.first_chunk::<4>()?);
                if word & 15 != 0 || word >> 4 != length as u32 {
                    return None;
                }
            } else {
                let span = quality_only_span(cigar, length)?;
                if int(4).checked_add(span)? > limit {
                    return None;
                }
                if inserts {
                    insert_span = Some(span);
                }
            }
            let len = length as usize;
            let (qual, tags) = v
                .get(n + cigar.len() + len.div_ceil(2)..)?
                .split_at_checked(len)?;
            if qual.first() == Some(&255) {
                return None;
            }
            if metrics {
                // Reject OQ, CG, duplicate keys and malformed or complex tags.
                // Coverage of the entire tag list matters even after RG.
                // BWA supplies one MQ. The plain scalar path proves both MC
                // and MQ are absent, preserving the distinct chimera rule.
                // Quality-only scans already accept the complete BWA layout
                // through scan_mate_quality. Check it before plain_pair_tags
                // to avoid visiting the same fields again after reaching RG.
                let bwa_mq = if inserts
                    || scalar_pair
                    || matches!(
                        scan,
                        QualityScan::PicardAlignment | QualityScan::ScalarMetrics
                    ) {
                    super::BinaryTagCodec::bwa_quality_tags(tags)
                } else {
                    None
                };
                // A quality-only collector needs no mate fields. The same
                // complete tag check proves the absence of OQ and CG even
                // when unrelated integer fields use more than one byte.
                let plain = scalar_pair || scan == QualityScan::ScalarMetrics;
                let no_mc =
                    bwa_mq.is_some() || (plain && super::BinaryTagCodec::plain_pair_tags(tags));
                let mate_quality = if no_mc {
                    bwa_mq
                } else if matches!(scan, QualityScan::XtMetrics | QualityScan::ScalarMetrics) {
                    super::BinaryTagCodec::scan_mate_quality::<true>(tags)?
                } else {
                    super::BinaryTagCodec::scalar_mate_quality(tags)?
                };
                let used = data.len() - rest.len();
                let projected = if inserts
                    || scalar_pair
                    || matches!(scan, QualityScan::Alignment | QualityScan::PicardAlignment)
                {
                    // A zero MAPQ or a mixed CIGAR is still ineligible for
                    // alignment summaries, including combined metric runs.
                    if (f[9] == 0 || insert_span.is_some()) && !(inserts && no_mc) {
                        return None;
                    }
                    let mate_length = if no_mc {
                        0
                    } else {
                        SAMRecord::checked_mate_length(tags)?
                    };
                    // checked_frame verified [size, fixed, variable, rest].
                    // Strip the size and tags, retaining the fixed header.
                    let row = super::ReadQualityInput::aligned(
                        &data[4..used - tags.len()],
                        mate_length,
                        mate_quality,
                    );
                    match insert_span {
                        Some(span) => row.with_insert_span(span),
                        None => row,
                    }
                } else {
                    let payload = &v[..v.len() - tags.len()];
                    super::ReadQualityInput::metric(payload, name.len(), len, flags)
                };
                return Some((used, projected));
            }
            // Validate *all* tag bytes including the suffix after RG.
            // Duplicate keys, CG, arrays and unknown groups use readTags.
            let (Some(group), None) = super::BinaryTagCodec::scalar_ids(tags)? else {
                return None;
            };
            if header.getReadGroup(group)?.getReadGroupId()? != group {
                return None;
            }
            Some((
                data.len() - rest.len(),
                super::ReadQualityInput::compact(std::str::from_utf8(name).ok()?, qual),
            ))
        })
    }

    pub(super) fn advance_read_quality(
        &mut self,
        pending: &mut Option<super::ReadQualityInput>,
        metrics: super::sam_reader::QualityScan,
    ) -> Result<Option<BAMRecord>> {
        if self.filter.is_some() || self.pointers.is_some() || !self.reader.packed_serial_scan {
            return self.nextRecord();
        }
        // Advance before exposing the predecessor, including across BGZF
        // boundaries. Validation failures retain the ordinary lookahead.
        if let Some(projected) = self.project_read_quality(metrics) {
            self.ordinal = self.ordinal.wrapping_add(1);
            *pending = Some(projected);
            Ok(self.next.take())
        } else {
            self.advance_input()
        }
    }

    // Only the single-pass local reader opts into direct, final output.
    // Filtered and asynchronous readers retain the normal adapter.
    pub(super) fn can_consume_text(&self) -> bool {
        self.reader.packed_serial_scan
            && self.reader.seekable
            && self.reader.input_file_name.is_some()
            && !self.reader.eager
            && self.reader.source.is_none()
            // The private text scan prefetches only compressed members.
            // Validation and one-record lookahead stay on the caller.
            && (self.reader.inflate_workers == 0
                || (self.reader.text_inflate && self.reader.inflate_workers == 1))
            && self.reader.decode_workers == 0
            && matches!(self.reader.stream, BamInput::Sync(_))
            && self.reader.factory.supports_read_end_projection()
            && self.reader.factory.supports_checked_index_projection()
            && matches!(
                self.reader.stringency,
                ValidationStringency::STRICT | ValidationStringency::SILENT
            )
            && self.decode_queue.is_none()
            && self.pointers.is_none()
            && self.filter.is_none()
            && !self.final_tags
    }
    // The first record has already passed synchronous lookahead. Only
    // decompress independent BGZF members ahead of the normal decoder.
    pub(super) fn start_marking_inflate(&mut self) -> bool {
        if self.closed
            || self.empty
            || self.ordinal != 1
            || self.next.is_none()
            || self.pointers.is_some()
            || self.filter.is_some()
            || self.decode_queue.is_some()
            || self.final_tags
            || self.reader.stringency != ValidationStringency::STRICT
            || self.reader.eager
            || !self.reader.seekable
            || self.reader.input_file_name.is_none()
            || self.reader.source.is_some()
            || self.reader.packed_serial_scan
            || self.reader.decode_workers != 0
            || self.reader.inflate_workers != 0
            || !self.reader.factory.supports_read_end_projection()
        {
            return false;
        }
        let BamInput::Sync(stream) = &mut self.reader.stream else {
            return false;
        };
        stream.start_inflate(1)
    }
    pub(super) fn reserve_output_tags(&mut self, bytes: usize) {
        self.codec.output_reserve = bytes.min(64);
    }
    fn read_record(&mut self) -> Result<Option<BAMRecord>> {
        let stream = &mut self.reader.stream;
        if let Some(pointers) = self.pointers.as_mut() {
            while stream.getFilePointer() >= self.limit {
                let Some(start) = pointers.next() else {
                    return Ok(None);
                };
                let Some(end) = pointers.next() else {
                    return Err(Error::IllegalArgument(
                        "Expected start and end file pointers".into(),
                    ));
                };
                stream.seek(start)?;
                self.limit = end;
                // A disposable reader may opt into prefetch after seeking
                // to a long BGZF range. Seeking to another member discards
                // the old queue. Only consumed members advance the virtual
                // pointer, and no records are decoded ahead of the iterator.
                if self.reader.inflate_workers > 0
                    && self.reader.stringency == ValidationStringency::SILENT
                    && self.reader.input_file_name.is_some()
                    && self.reader.source.is_none()
                    && ((end as u64) >> 16).saturating_sub((start as u64) >> 16) >= 1 << 20
                {
                    if let BamInput::Sync(input) = &mut *stream {
                        input.start_inflate(self.reader.inflate_workers);
                    }
                }
            }
        }
        let start = self.reader.source.as_ref().map(|_| stream.getFilePointer());
        let filename = self.reader.input_file_name.as_deref();
        if let (Some(queue), BamInput::Sync(input)) = (&mut self.decode_queue, &mut *stream) {
            let row = queue.read(input, &self.codec, filename)?;
            if row.is_some() {
                self.ordinal = self.ordinal.wrapping_add(1)
            }
            return Ok(row);
        }
        let decoded = match stream {
            BamInput::Sync(input) => {
                // Keep spans, custom stream sources and reserved output
                // buffers on their original path. Only a complete frame in
                // one member can avoid the per-field BinaryCodec adapter.
                if !input.prepare_bam_record(|| {
                    filename.is_some()
                        && start.is_none()
                        && self.pointers.is_none()
                        && self.filter.is_none()
                        && self.codec.output_reserve == 0
                        && self.reader.stringency == ValidationStringency::SILENT
                        && !self.reader.eager
                }) {
                    return Ok(None);
                }
                self.codec.decodeFromBGZF(input, filename)
            }
            BamInput::Async(input) => self.codec.decodeFromCramInput(input.as_mut(), filename),
        };
        let Some(mut record) = decoded? else {
            return Ok(None);
        };
        self.ordinal = self.ordinal.wrapping_add(1);
        record.setValidationStringency(self.reader.stringency);
        if let Some(start) = start {
            let chunk = Chunk::new(start, stream.getFilePointer());
            if self.filter.is_some() {
                // The internal interval filters and validation do not use
                // source metadata. Save the offsets and allocate a file span
                // only when this lookahead becomes a visible record.
                self.underlying_chunk = Some(chunk);
            } else {
                self.attach_source(&mut record, chunk);
            }
        }
        Ok(Some(record))
    }
    fn attach_source(&self, record: &mut BAMRecord, chunk: Chunk) {
        record.setFileSource(Arc::new(SAMFileSource::new(
            self.reader.source.clone(),
            Some(BAMFileSpan::fromChunk(chunk)),
        )));
    }
    // Java installs the decoded record before validation. A read or factory
    // failure retains the previous lookahead, while a validation failure
    // leaves the newly decoded record available to the next call.
    fn advance_input(&mut self) -> Result<Option<BAMRecord>> {
        self.advance_for_read_end(false)
    }

    fn advance_for_read_end(&mut self, read_end: bool) -> Result<Option<BAMRecord>> {
        let decoded = self.read_record()?;
        let slot = if self.filter.is_some() {
            &mut self.underlying
        } else {
            &mut self.next
        };
        let previous = std::mem::replace(slot, decoded);
        self.deferred_eager = false;
        let Some(record) = slot.as_mut() else {
            return Ok(previous);
        };
        let policy = self.reader.stringency;
        if policy != ValidationStringency::SILENT {
            let strict = policy == ValidationStringency::STRICT;
            // An indexed query still validates every decoded lookahead
            // before interval matching, including rows that get discarded.
            let packed = strict
                && ((self.reader.packed_serial_scan
                    && self.filter.is_none()
                    && self.pointers.is_none())
                    || (self.reader.packed_interval_queries
                        && self.filter.is_some()
                        && self.pointers.is_some()))
                && !self.reader.eager
                && self.reader.source.is_none()
                && self.decode_queue.is_none()
                && self.reader.factory.supports_read_end_projection();
            if let Some(errors) =
                SAMRecord::validateFields(record, strict, packed, self.final_tags)?
            {
                for mut e in errors {
                    e.setRecordNumber(self.ordinal);
                    if strict {
                        return Err(Error::Format(format!("SAM validation error: {e}")));
                    }
                    eprintln!("Ignoring SAM validation error: {e}");
                }
            }
        }
        if self.reader.eager && self.decode_queue.is_none() {
            // Preserve errors in the input lookahead, even if the filter will
            // reject the record. Only defer infallible materialization.
            self.deferred_eager = self.filter.is_some()
                && policy == ValidationStringency::SILENT
                && record.canDeferEagerFields()?;
            // A private single-pass reader can validate the same packed
            // fields as DecodeQueue without constructing a worker or reading
            // ahead. Never relax public eager iteration or region queries.
            let packed = self.reader.packed_serial_scan
                && self.filter.is_none()
                && self.pointers.is_none()
                && self.reader.source.is_none()
                && policy == ValidationStringency::SILENT
                && matches!(self.reader.stream, BamInput::Sync(_))
                && if read_end {
                    record.can_defer_read_end_fields()?
                } else {
                    record.can_defer_fields(true)?
                };
            if !self.deferred_eager && !packed {
                record.eagerDecode()?;
            }
        }
        Ok(previous)
    }
    fn advance(&mut self) -> Result<Option<BAMRecord>> {
        if self.filter.is_none() {
            return self.advance_input();
        }
        // A filtered iterator has its own lookahead. Update it only when
        // the wrapped iterator and the filter both completed successfully.
        while self.underlying.is_some() {
            let chunk = self.underlying_chunk;
            let deferred_eager = self.deferred_eager;
            let Some(mut record) = self.advance_input()? else {
                break;
            };
            let Some(filter) = self.filter.as_mut() else {
                break;
            };
            match filter.compareToBAMFilter(&mut record)? {
                FilteringIteratorState::MATCHES_FILTER => {
                    if deferred_eager {
                        record.eagerDecode()?;
                    }
                    if let Some(chunk) = chunk {
                        self.attach_source(&mut record, chunk);
                    }
                    return Ok(self.next.replace(record));
                }
                FilteringIteratorState::STOP_ITERATION => break,
                FilteringIteratorState::CONTINUE_ITERATION => {}
            }
        }
        Ok(self.next.take())
    }
    pub fn getVirtualFilePointer(&self) -> i64 {
        self.reader.getVirtualFilePointer()
    }
    pub fn hasNext(&self) -> Result<bool> {
        if self.closed && !self.empty {
            return Err(Error::ClosedIterator);
        }
        Ok(self.next.is_some())
    }
    /// Java's empty, unfiltered and filtered iterators differ at exhaustion.
    /// Rust Iterator::next instead returns None for all three.
    pub fn nextRecord(&mut self) -> Result<Option<BAMRecord>> {
        if !self.hasNext()? {
            if self.empty {
                return Err(Error::NoSuchElement("next called on empty iterator".into()));
            }
            if self.filter.is_some() {
                return Err(Error::NoSuchElement(
                    "BAMQueryFilteringIterator: no next element available".into(),
                ));
            }
            // BAMFileIterator.next() still advances its lookahead when the
            // current record is null. This can move the virtual pointer
            // past an empty BGZF member. Iterator::next keeps Rust semantics.
        }
        self.advance()
    }
    pub fn remove(&self) -> Result<()> {
        Err(Error::Unsupported("Not supported: remove".into()))
    }
    pub fn close(&mut self) {
        self.closed = true;
        self.decode_queue = None;
        self.next = None;
        self.underlying = None;
    }
}
impl Iterator for BAMFileIterator<'_, '_> {
    type Item = Result<BAMRecord>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.closed || self.next.is_none() {
            return None;
        }
        self.advance().transpose()
    }
}

#[cfg(test)]
mod read_end_span_tests {
    use super::BAMFileIterator;

    #[test]
    fn reference_span_keeps_deletions_but_ignores_insertions_and_clips() {
        let cigar: Vec<u8> = [(2u32, 4), (7, 0), (1, 1), (4, 0), (3, 2), (8, 0), (5, 4)]
            .into_iter()
            .flat_map(|(n, op)| ((n << 4) | op).to_le_bytes())
            .collect();
        let project = |len, pos, limit, rev| {
            BAMFileIterator::project_cigar_coordinate(&cigar, len, pos, limit, rev)
        };
        assert_eq!(project(27, 20, 42, false), Some((19, 22)));
        assert_eq!(project(27, 20, 42, true), Some((47, 22)));
        assert_eq!(project(26, 20, 42, true), None);
        assert_eq!(project(27, 20, 41, true), None);
        assert_eq!(project(27, -1, 42, false), None);
        assert_eq!(project(27, i32::MAX - 22, i32::MAX, true), None);
    }
}

#[cfg(test)]
mod quality_only_tests {
    use super::quality_only_span;
    fn words(parts: &[(u32, u32)]) -> Vec<u8> {
        parts
            .iter()
            .flat_map(|&(n, op)| ((n << 4) | op).to_le_bytes())
            .collect()
    }
    #[test]
    fn projection_requires_declared_length_and_exact_spans() {
        for (cigar, span) in [
            (words(&[(2, 4), (5, 0)]), 5),
            (words(&[(5, 0), (2, 4)]), 5),
            (words(&[(3, 0), (2, 1), (2, 0)]), 5),
            (words(&[(3, 0), (2, 2), (4, 0)]), 9),
        ] {
            assert_eq!(quality_only_span(&cigar, 7), Some(span));
            assert_eq!(quality_only_span(&cigar, 6), None);
            assert_eq!(quality_only_span(&cigar, 8), None);
            assert_eq!(quality_only_span(&cigar[1..], 7), None);
        }
    }
    #[test]
    fn unrecognized_shapes_retain_fallback() {
        for op in 0..16 {
            if op != 1 && op != 2 {
                assert_eq!(
                    quality_only_span(&words(&[(3, 0), (1, op), (2, 0)]), 6),
                    None
                );
            }
            assert_eq!(
                quality_only_span(&words(&[(3, 0), (0, op), (2, 0)]), 5),
                None
            );
        }
        assert_eq!(quality_only_span(&words(&[(3, 4), (5, 3)]), 8), None);
        assert_eq!(
            quality_only_span(
                &words(&[(268435455, 0), (268435455, 2), (268435455, 0)]),
                536870910
            ),
            Some(805306365)
        );
    }
}
