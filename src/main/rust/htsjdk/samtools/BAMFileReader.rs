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
    pub const fn indexExtension(self) -> &'static str {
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
    pub fn withAsyncOptions(
        path: impl AsRef<Path>,
        index: Option<&Path>,
        eagerDecode: bool,
        useAsynchronousIO: bool,
        stringency: ValidationStringency,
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
        stringency: ValidationStringency,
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
    pub fn fromSeekableWithIndex(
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
    pub fn fromInputStreamWithAsyncIo(
        stream: impl Read + Send + 'static,
        index: Option<&Path>,
        eagerDecode: bool,
        useAsynchronousIO: bool,
        stringency: ValidationStringency,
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
    pub fn fromSeekableWithAsyncIo(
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
    pub fn fromSeekableWithIndexAndAsyncIo(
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
        stringency: ValidationStringency,
        factory: Factory,
        name: Option<&str>,
    ) -> Result<Self> {
        let header = Self::readHeader(
            &mut BinaryCodec::fromInputStream(&mut stream),
            stringency,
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
            packed_interval_queries: false,
            inflate_workers: 0,
            eager,
            stringency,
            factory,
            source: None,
        })
    }
    pub fn findVirtualOffsetOfFirstRecord(path: impl AsRef<Path>) -> Result<i64> {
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
    pub fn findVirtualOffsetOfFirstRecordInStream(stream: &mut dyn SeekableStream) -> Result<i64> {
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
                return Err(Error::Format(format!("Number of sequences in text header ({}) != number of sequences in binary header ({count}) for file {source}",dict.size())));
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
        Ok(header)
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
    pub fn enableFileSource(&mut self, reader: Option<Source>, enabled: bool) {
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
    pub fn enableCrcChecking(&mut self, enabled: bool) {
        self.stream.setCheckCrcs(enabled);
    }
    pub fn setSAMRecordFactory(&mut self, factory: Factory) {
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
    pub fn hasBrowseableIndex(&mut self) -> Result<bool> {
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
    pub(super) fn full_iterator(&mut self, final_tags: bool) -> Result<BAMFileIterator<'_, 'a>> {
        self.open_header()?;
        if self.seekable {
            self.stream.seek(self.first)?;
        }
        BAMFileIterator::with_tag_policy(self, None, None, false, final_tags)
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
        Self::with_tag_policy(reader, pointers, filter, empty, false)
    }
    fn with_tag_policy(
        reader: &'reader mut BAMFileReader<'input>,
        pointers: Option<Vec<i64>>,
        filter: Option<Box<dyn BAMIteratorFilter>>,
        empty: bool,
        final_tags: bool,
    ) -> Result<Self> {
        let final_tags = final_tags
            && reader.stringency == ValidationStringency::STRICT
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
        if reader.inflate_workers > 0
            && reader.stringency == ValidationStringency::SILENT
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
            if previous < 0
                || int(0) != previous
                || fixed[14] & 4 != 0
                || u16::from_le_bytes([fixed[12], fixed[13]]) != 1
            {
                return None;
            }
            let contig = header.getSequenceByIndex(previous)?;
            if int(20) != -1 && int(20) != previous {
                header.getSequenceByIndex(int(20))?;
            }
            // A single, positive M spanning the complete sequence cannot
            // encode a CG sentinel. All other CIGARs take the full path.
            let offset = int(4);
            let length = int(16);
            let end = offset.checked_add(length)?;
            if offset < 0
                || length <= 0
                || end > contig.getSequenceLength()
                || end > super::GenomicIndexUtil::BIN_GENOMIC_SPAN
            {
                return None;
            }
            let n = usize::from(fixed[8]);
            let name = variable.get(..n)?.strip_suffix(&[0])?;
            let word = u32::from_le_bytes(*variable.get(n..)?.first_chunk::<4>()?);
            if name.is_empty()
                || !name.is_ascii()
                || name.contains(&0)
                || word & 15 != 0
                || word >> 4 != length as u32
            {
                return None;
            }
            let len = length as usize;
            let tags = variable.get(n + 4 + len.div_ceil(2) + len..)?;
            if checked {
                // A single, positive in-bounds M covers exactly l_seq
                // bases. Its packed qualities are absent or have that
                // same length. A mapped MAPQ already fits in one byte.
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
                    .or_else(|| self.next.as_ref()?.getReferenceIndex().ok())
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
    // Peek only within an already decompressed block. A miss consumes
    // nothing, including on truncated, unusual or cross-block frames.
    fn project_read_end(&mut self) -> Option<super::CompactReadEnd> {
        if !self.reader.packed_serial_scan
            || !self.reader.eager
            || self.reader.stringency != ValidationStringency::SILENT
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
            // Exclude unmapped, secondary, supplementary and QC failures.
            if flags & 0xb0d != 1
                || !matches!(flags & 0xc0, 0x40 | 0x80)
                || u16::from_le_bytes([f[12], f[13]]) != 1
            {
                return None;
            }
            let int = |i: usize| i32::from_le_bytes([f[i], f[i + 1], f[i + 2], f[i + 3]]);
            let reference = int(0);
            if reference < 0 || int(20) != reference {
                return None;
            }
            header.getSequenceByIndex(reference)?;
            let len = usize::try_from(int(16)).ok()?;
            let n = usize::from(f[8]);
            let name = v.get(..n)?.strip_suffix(&[0])?;
            if name.is_empty() || !name.is_ascii() || name.contains(&0) || len == 0 {
                return None;
            }
            let word = u32::from_le_bytes(*v.get(n..)?.first_chunk::<4>()?);
            if word & 15 != 0 || (word >> 4) as usize != len {
                return None;
            }
            let (qual, tags) = v.get(n + 4 + len.div_ceil(2)..)?.split_at_checked(len)?;
            if qual.first() == Some(&255) {
                return None;
            }
            let (Some(group), None) = super::BinaryTagCodec::scalar_ids(tags)? else {
                return None;
            };
            let id = header.getReadGroup(group)?.getReadGroupId()?;
            if id != group {
                return None;
            }
            let mut key = String::with_capacity(id.len() + name.len());
            key.push_str(id);
            key.push_str(std::str::from_utf8(name).ok()?);
            let reverse = flags & 16 != 0;
            let coordinate = int(4).wrapping_add(if reverse { len as i32 } else { 1 });
            let score = super::DuplicateScoringStrategy::sum_quality_score(qual);
            Some((
                data.len() - rest.len(),
                super::CompactReadEnd {
                    reference,
                    coordinate,
                    reverse,
                    first: flags & 64 != 0,
                    score,
                    key,
                    group_len: id.len(),
                },
            ))
        })
    }

    pub(super) fn advance_read_end(
        &mut self,
        pending: &mut Option<super::CompactReadEnd>,
    ) -> Result<Option<BAMRecord>> {
        if self.filter.is_some() || self.pointers.is_some() || !self.reader.packed_serial_scan {
            return self.nextRecord();
        }
        // Advance before exposing the predecessor. An invalid next record
        // must fail at exactly the same point as ordinary eager iteration.
        if let Some(projected) = self.project_read_end() {
            self.ordinal = self.ordinal.wrapping_add(1);
            *pending = Some(projected);
            Ok(self.next.take())
        } else {
            self.advance_input()
        }
    }

    // Accept only a complete, unambiguous subset of valid STRICT records.
    // A miss consumes no bytes, so the ordinary reader owns all diagnostics.
    fn project_read_quality(&mut self) -> Option<super::ReadQualityInput> {
        if !self.reader.packed_serial_scan
            || self.reader.eager
            || self.reader.stringency != ValidationStringency::STRICT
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
            // one end flag and no duplicate, supplementary or QC flags.
            if !matches!(flags, 83 | 99 | 147 | 163) || u16::from_le_bytes([f[12], f[13]]) != 1 {
                return None;
            }
            let int = |i: usize| i32::from_le_bytes([f[i], f[i + 1], f[i + 2], f[i + 3]]);
            let reference = int(0);
            if reference < 0 || int(20) != reference || int(28) < -SAMRecord::MAX_INSERT_SIZE {
                return None;
            }
            // BAM positions are zero-based. Both start positions and the
            // end of the only alignment block must fit on the reference.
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
            // One positive length M is valid in Cigar.isValid, is not a
            // long-CIGAR sentinel and consumes exactly the declared bases.
            let word = u32::from_le_bytes(*v.get(n..)?.first_chunk::<4>()?);
            if word & 15 != 0 || word >> 4 != length as u32 {
                return None;
            }
            let len = length as usize;
            let (qual, tags) = v.get(n + 4 + len.div_ceil(2)..)?.split_at_checked(len)?;
            if qual.first() == Some(&255) {
                return None;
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
    ) -> Result<Option<BAMRecord>> {
        if self.filter.is_some() || self.pointers.is_some() || !self.reader.packed_serial_scan {
            return self.nextRecord();
        }
        // Advance before exposing the predecessor, including across BGZF
        // boundaries. Validation failures retain the ordinary lookahead.
        if let Some(projected) = self.project_read_quality() {
            self.ordinal = self.ordinal.wrapping_add(1);
            *pending = Some(projected);
            Ok(self.next.take())
        } else {
            self.advance_input()
        }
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
            BamInput::Sync(input) => self.codec.decodeFromBGZF(input, filename),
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
            if let Some(errors) = SAMRecord::validateFields(record, strict, packed, self.final_tags)? {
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
                && record.can_defer_fields(true)?;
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
            return Ok(None);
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
