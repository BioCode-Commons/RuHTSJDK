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
    bam_record::PackedInput,
    seekablestream::SeekableStream,
    util::{
        heap_limit, held_messages, zip::InflaterFactory, AsyncBlockCompressedInputStream,
        BinaryCodec, BlockCompressedInputStream, BlockGunzipper, BufferedLineReader,
        FileExtensions, IOUtil, RuntimeIOException,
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
                } else if e.kind() == io::ErrorKind::UnexpectedEof && e.get_ref().is_none() {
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
            Self::Io(e) => BinaryCodec::read_message(e),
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
    fn position(&self) -> Result<i64> {
        match self {
            Self::Sync(input) => input.tryFilePointer(),
            Self::Async(input) => input.tryFilePointer(),
        }
        .map_err(Error::IllegalArgument)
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
    pub(super) packed_serial_scan: bool,
    pub(super) packed_interval_queries: bool,
    pub(super) eager_scalar_tags: bool,
    regular_file: bool,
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
        let name = IOUtil::displayPath(path);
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
        reader.regular_file = path.is_file();
        if let Some(idx) = reader.index_file.as_ref() {
            if SamFiles::lastModified(idx) < SamFiles::lastModified(path) - 5000 {
                held_messages::err_line(format!(
                    "WARNING: BAM index file {} is older than BAM {}",
                    IOUtil::displayPath(idx).display(),
                    name.display()
                ));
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
    /// Read one compressed block at a time, never beyond the current block.
    pub(super) fn fromUnbufferedStream(
        stream: impl Read + 'a,
        stringency: ValidationStringency,
        factory: Factory,
        inflater: InflaterFactory,
    ) -> Result<Self> {
        let input = BlockCompressedInputStream::withOptions(stream, false, inflater);
        let input = BamInput::Sync(Box::new(input));
        Self::fromCompressed(input, false, None, false, stringency, factory, None)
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
        let first = if seekable { stream.position()? } else { 0 };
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
            packed_serial_scan: false,
            packed_interval_queries: false,
            eager_scalar_tags: false,
            regular_file: false,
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
        compressed.tryFilePointer().map_err(Error::IllegalArgument)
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
            heap_limit::check_list(count)?;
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
        self.full_traversal(TagTraversal::Normal)
    }
    pub(super) fn final_iterator(&mut self) -> Result<BAMFileIterator<'_, 'a>> {
        self.full_traversal(TagTraversal::Final)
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
            .seek(if start == -1 { self.first } else { start })
            .map_err(|e| {
                if !RuntimeIOException::is_checked(&e) {
                    return e;
                }
                let message = "IOException seeking to unmapped reads";
                io::Error::new(
                    e.kind(),
                    RuntimeIOException::withMessageAndCause(message, e),
                )
            })?;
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
        Ok(Some(BAMFileSpan::merge(&mut spans)?))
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
    /// It fails in the part of a damaged block behind its first 64 KiB.
    pub fn getVirtualFilePointer(&self) -> Result<i64> {
        self.stream.position()
    }
}

// Equivalence: EQH-PACKED-VALIDATION
/// `packed` keeps fields encoded that a private pass does not need, see `PackedInput`.
fn validate_record(
    record: &mut BAMRecord,
    policy: ValidationStringency,
    ordinal: i64,
    packed: Option<LastUse>,
) -> Result<()> {
    if policy != ValidationStringency::SILENT {
        let strict = policy == ValidationStringency::STRICT;
        let errors = match packed {
            Some(use_) => {
                let last = matches!(use_, LastUse::Whole);
                SAMRecord::validateFields(&mut PackedInput::new(record, last), strict)
            }
            None => SAMRecord::validateFields(record, strict),
        };
        if let Some(errors) = errors? {
            for mut e in errors {
                e.setRecordNumber(ordinal);
                if strict {
                    return Err(Error::Format(format!("SAM validation error: {e}")));
                }
                crate::err_println!("Ignoring SAM validation error: {e}");
            }
        }
    }
    Ok(())
}

// Equivalence: EQH-BAM-METRIC-BATCH
/// A prefix of a private scan. The first record is the iterator's validated
/// lookahead. All subsequent complete frames fit in one BGZF buffer.
pub struct RecordBatch {
    first: BAMRecord,
    bytes: Vec<u8>,
    count: usize,
    ordinal: i64,
    header: Arc<SAMFileHeader>,
    policy: ValidationStringency,
    eager: bool,
    boundary: Result<()>,
    messages: Vec<super::util::held_messages::HeldMessage>,
}

impl RecordBatch {
    pub fn count(&self) -> usize {
        self.count
    }

    // Equivalence: EQH-BAM-METRIC-BATCH
    /// Like repeated next() calls: a failure in the successor hides its
    /// predecessor. Deliver diagnostics with the result, in input order.
    pub fn visit<E: From<super::SamReaderError>>(
        self,
        mut accept: impl FnMut(&SAMRecord) -> std::result::Result<(), E>,
    ) -> (
        std::result::Result<(), E>,
        Vec<super::util::held_messages::HeldMessage>,
    ) {
        self.visit_mut(|record| accept(record))
    }

    // Equivalence: EQH-BAM-METRIC-BATCH
    /// Each record belongs exclusively to the callback until it returns.
    /// Mutations cannot affect the already decoded lookahead.
    pub fn visit_mut<E: From<super::SamReaderError>>(
        self,
        mut accept: impl FnMut(&mut SAMRecord) -> std::result::Result<(), E>,
    ) -> (
        std::result::Result<(), E>,
        Vec<super::util::held_messages::HeldMessage>,
    ) {
        use super::util::held_messages;
        held_messages::apart(|| {
            let mut previous = self.first;
            // The record before the previous one
            let mut last = None;
            let mut bytes = self.bytes.as_slice();
            let mut ordinal = self.ordinal;
            while !bytes.is_empty() {
                let (fixed, variable, rest) =
                    BAMRecordCodec::checked_frame(bytes).expect("checked frame");
                ordinal = ordinal.wrapping_add(1);
                let last_one = last.take();
                let decode = || -> Result<BAMRecord> {
                    let mut next =
                        BAMRecordCodec::decode_after(last_one, &self.header, fixed, variable)?;
                    next.setValidationStringency(self.policy);
                    validate_record(&mut next, self.policy, ordinal, None)?;
                    if self.eager {
                        next.eagerDecode()?;
                    }
                    Ok(next)
                };
                let next = decode().map_err(super::SamReaderError::from)?;
                let mut record = previous.into_boxed_reader_record();
                accept(&mut record)?;
                last = Some(record);
                previous = next;
                bytes = rest;
            }
            held_messages::release(self.messages);
            self.boundary.map_err(super::SamReaderError::from)?;
            accept(&mut previous.into_boxed_reader_record())
        })
    }
}

// Keep decoded fallbacks on the stack. Most rows are projected, and a
// cross-block or unusual row need not allocate a second record wrapper.
#[allow(clippy::large_enum_variant)]
pub(super) enum IndexFrame {
    Decoded(BAMRecord),
    Projected(super::BAMIndexInput),
}

// Equivalence: EQH-PACKED-VALIDATION
/// Who goes through the file, which decides about the tags that stay encoded. A normal
/// reader decodes them for the validation, and then shallow clones share their arrays.
#[derive(Clone, Copy, PartialEq)]
enum TagTraversal {
    Normal,
    Final,
    CoordinateSort,
}

// Equivalence: EQH-PACKED-VALIDATION
/// What a private pass leaves encoded after the validation
#[derive(Clone, Copy)]
enum LastUse {
    /// The tags, if they are few and simple, and the qualities
    Scalars,
    /// Every field that is known to be valid
    Whole,
}

// Equivalence: EQH-READ-END-PROJECTION
/// The rows that a scan for read ends takes besides the plain ones.
#[derive(Clone, Copy, Default)]
pub(super) struct ReadEndScan {
    /// Unpaired reads, too, and pairs with long tables of tags
    pub(super) fragments: bool,
    /// Rows with a PG, whose value goes with them
    pub(super) capture_program: bool,
    /// Score a read by the length of its alignment.
    pub(super) score_reference_span: bool,
}

// Equivalence: EQH-QUALITY-PROJECTION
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
    validation_end: Option<Option<bool>>,
    /// A final pass under STRICT, or one of a private sort
    final_tags: bool,
    /// The PG of the last short read end that had one, for the next ones with the same.
    program: Option<Arc<str>>,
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
        Self::with_tag_policy(reader, pointers, filter, empty, TagTraversal::Normal)
    }
    // Equivalence: EQH-PACKED-VALIDATION
    fn with_tag_policy(
        reader: &'reader mut BAMFileReader<'input>,
        pointers: Option<Vec<i64>>,
        filter: Option<Box<dyn BAMIteratorFilter>>,
        empty: bool,
        traversal: TagTraversal,
    ) -> Result<Self> {
        let final_tags = match traversal {
            TagTraversal::Normal => false,
            TagTraversal::Final => reader.stringency == ValidationStringency::STRICT,
            TagTraversal::CoordinateSort => reader.stringency != ValidationStringency::SILENT,
        } && reader.input_file_name.is_some()
            && reader.seekable
            && !reader.eager
            && reader.source.is_none()
            && reader.factory.supports_read_end_projection();
        let codec = BAMRecordCodec::withFactory(reader.header.clone(), reader.factory.clone());
        // Keep the frame and all record allocations on the consuming
        // thread. Only independent BGZF members cross a thread boundary.
        if reader.regular_file && !empty && pointers.is_none() && filter.is_none() {
            if let BamInput::Sync(stream) = &mut reader.stream {
                stream.start_inflate();
            }
        }
        let mut it = Self {
            reader,
            codec,
            pointers: pointers.map(Vec::into_iter),
            limit: -1,
            filter,
            next: None,
            underlying: None,
            underlying_chunk: None,
            deferred_eager: false,
            validation_end: None,
            final_tags,
            program: None,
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
    // Equivalence: EQH-BAM-METRIC-BATCH
    pub(super) fn take_batch(&mut self, reference: i32, limit: usize) -> Option<RecordBatch> {
        if limit == 0
            || self.closed
            || self.filter.is_some()
            || self.pointers.is_some()
            || !self.reader.regular_file
            || self.reader.source.is_some()
            || self.reader.packed_serial_scan
            || self.reader.stringency == ValidationStringency::LENIENT
            || !self.reader.factory.supports_metric_batches()
        {
            return None;
        }
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        let first = self.next.as_ref()?;
        if first.getReferenceIndex().ok()? != reference || !first.has_batch_bases() {
            return None;
        }
        let header = self.reader.header.clone()?;
        let mut count = 1;
        let bytes = input.takeBuffered(|data| {
            let mut rest = data;
            while count < limit {
                let Some((f, v, tail)) = BAMRecordCodec::checked_frame(rest) else {
                    break;
                };
                let word = |i: usize| i32::from_le_bytes([f[i], f[i + 1], f[i + 2], f[i + 3]]);
                let bases = usize::from(f[8]) + 4 * usize::from(u16::from_le_bytes([f[12], f[13]]));
                if word(0) != reference
                    || !(1..=4096).contains(&word(16))
                    || bases + (word(16) as usize).div_ceil(2) > v.len()
                {
                    break;
                }
                count += 1;
                rest = tail;
            }
            let used = data.len() - rest.len();
            Some((used, data[..used].to_vec()))
        })?;
        let ordinal = self.ordinal;
        self.ordinal = ordinal.wrapping_add(count as i64 - 1);
        let first = self.next.take()?;
        let (boundary, messages) =
            super::util::held_messages::apart(|| self.advance_input().map(drop));
        if boundary.is_err() {
            self.next = None;
        }
        Some(RecordBatch {
            first,
            bytes,
            count,
            ordinal,
            header,
            policy: self.reader.stringency,
            eager: self.reader.eager,
            boundary,
            messages,
        })
    }

    // Equivalence: EQH-INDEX-PROJECTION
    fn project_index_alignment(&mut self, previous: i32) -> Result<Option<super::BAMIndexInput>> {
        let checked = self.reader.stringency != ValidationStringency::SILENT;
        let (Some(header), BamInput::Sync(input)) =
            (self.reader.header.as_deref(), &mut self.reader.stream)
        else {
            return Ok(None);
        };
        let before = input.filePointer()?;
        let place = input.takeBuffered(|data| {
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
        });
        let Some((start, end)) = place else {
            return Ok(None);
        };
        let chunk = Chunk::new(before, input.filePointer()?);
        Ok(Some(super::BAMIndexInput::mapped(
            previous, start, end, chunk,
        )))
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

    // Equivalence: EQH-INDEX-PROJECTION
    // Both consumers need the same virtual offsets and lookahead, but
    // the streaming indexer only asks the fallback record for its CIGAR.
    pub(super) fn index_frames(
        mut self,
    ) -> impl Iterator<Item = Result<IndexFrame>> + 'reader + use<'reader, 'input> {
        let eligible = self.filter.is_none()
            && self.pointers.is_none()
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
            let reference = match &pending {
                _ if !eligible => None,
                Some(row) => row.reference(),
                // The indexer has not compared the reference of a record without a position. The
                // next one needs its record for the error if it is not the current reference.
                None => self
                    .next
                    .as_ref()
                    .filter(|r| r.getAlignmentStart() != SAMRecord::NO_ALIGNMENT_START)
                    .and_then(|r| r.getReferenceIndex().ok()),
            };
            let projected = match reference {
                Some(reference) => self.project_index_alignment(reference),
                None => Ok(None),
            };
            let step = projected.and_then(|row| match row {
                Some(row) => {
                    self.ordinal = self.ordinal.wrapping_add(1);
                    Ok((Some(row), self.next.take()))
                }
                None => Ok((None, self.advance_input()?)),
            });
            match step {
                Ok((projected, full)) => match std::mem::replace(&mut pending, projected) {
                    Some(row) => Some(Ok(IndexFrame::Projected(row))),
                    None => full.map(|row| Ok(IndexFrame::Decoded(row))),
                },
                Err(error) => {
                    // After a failed read the preceding record is still the next one. A record
                    // that fails its validation has already taken its place.
                    if self.next.is_some() {
                        pending = None;
                    }
                    Some(Err(error))
                }
            }
        })
    }

    // Equivalence: EQH-READ-END-PROJECTION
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

    // Equivalence: EQH-READ-END-PROJECTION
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
        super::BinaryTagCodec::scan_ascii_tags(tags, width, |key, value, _| {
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

    // Equivalence: EQH-READ-END-PROJECTION
    // Peek only within an already decompressed block. A miss consumes
    // nothing, including on truncated, unusual or cross-block frames.
    fn project_read_end(
        &mut self,
        scan: Option<ReadEndScan>,
    ) -> Option<(super::CompactReadEnd, bool)> {
        if !self.reader.packed_serial_scan
            || !self.reader.eager
            || self.reader.stringency != ValidationStringency::SILENT
            || self.reader.source.is_some()
            || !self.reader.factory.supports_read_end_projection()
        {
            return None;
        }
        let header = self.reader.header.as_deref()?;
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        let last_program = &mut self.program;
        let extended = scan.is_some();
        let scan = scan.unwrap_or(ReadEndScan {
            capture_program: true,
            ..ReadEndScan::default()
        });
        input.takeBuffered(|data| {
            let (f, v, rest) = BAMRecordCodec::checked_frame(data)?;
            let flags = u16::from_le_bytes([f[14], f[15]]);
            let count = usize::from(u16::from_le_bytes([f[12], f[13]]));
            let int = |i: usize| i32::from_le_bytes([f[i], f[i + 1], f[i + 2], f[i + 3]]);
            let reference = int(0);
            if reference < 0 || (count != 1 && !(extended && (2..=16).contains(&count))) {
                return None;
            }
            let fragment = flags & 1 == 0;
            if fragment {
                // Primary, mapped and unpaired, without any field of a mate.
                if !scan.fragments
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
                // Exclude unmapped, secondary, supplementary and QC failures.
                return None;
            }
            let sequence = header.getSequenceByIndex(reference)?;
            let len = usize::try_from(int(16)).ok()?;
            let n = usize::from(f[8]);
            let name = v.get(..n)?.strip_suffix(&[0])?;
            if name.is_empty() || !name.is_ascii() || name.contains(&0) || len == 0 {
                return None;
            }
            let reverse = flags & 16 != 0;
            let after_cigar = n + 4 * count;
            let cigar = v.get(n..after_cigar)?;
            let (coordinate, span) = if count == 1 && !fragment && !scan.score_reference_span {
                let word = u32::from_le_bytes(*cigar.first_chunk::<4>()?);
                if word & 15 != 0 || (word >> 4) as usize != len {
                    return None;
                }
                let end = if reverse { len as i32 } else { 1 };
                (int(4).wrapping_add(end), len as i32)
            } else {
                let limit = sequence.getSequenceLength();
                Self::project_cigar_coordinate(cigar, len, int(4), limit, reverse)?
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
            // Large tables often have arrays, which the short list of scalars does not take.
            let (group, program) = if fragment || (scan.fragments && tags.len() > 256) {
                Self::fragment_ids(tags, len, scan.capture_program)?
            } else {
                let (group, program) = super::BinaryTagCodec::scalar_ids(tags)?;
                if program.is_some() && !scan.capture_program {
                    return None;
                }
                (group?, program)
            };
            let id = header.getReadGroup(group)?.getReadGroupId()?;
            if id != group {
                return None;
            }
            let mut key = String::with_capacity(id.len() + name.len());
            key.push_str(id);
            key.push_str(std::str::from_utf8(name).ok()?);
            // Each end is scored for itself, without a mate CIGAR.
            let score = if scan.score_reference_span {
                span.min(i32::from(i16::MAX / 2)) as i16
            } else {
                super::DuplicateScoringStrategy::sum_quality_score(qual)
            };
            let program = program.map(|id| match last_program {
                Some(last) if **last == *id => last.clone(),
                _ => last_program.insert(id.into()).clone(),
            });
            let row = super::CompactReadEnd {
                reference,
                alignment_start: int(4).wrapping_add(1),
                coordinate,
                reverse,
                first: flags & 64 != 0,
                score,
                key,
                group_len: id.len(),
                program,
            };
            Some((data.len() - rest.len(), (row, fragment)))
        })
    }

    // Equivalence: EQH-READ-END-PROJECTION
    /// The pending row comes with whether it is a fragment.
    pub(super) fn advance_read_end(
        &mut self,
        pending: &mut Option<(super::CompactReadEnd, bool)>,
        scan: Option<ReadEndScan>,
    ) -> Result<Option<BAMRecord>> {
        if self.filter.is_some() || self.pointers.is_some() || !self.reader.packed_serial_scan {
            return self.nextRecord();
        }
        // Advance before exposing the predecessor. An invalid next record
        // must fail at exactly the same point as ordinary eager iteration.
        if let Some(projected) = self.project_read_end(scan) {
            self.ordinal = self.ordinal.wrapping_add(1);
            *pending = Some(projected);
            Ok(self.next.take())
        } else {
            self.advance_input()
        }
    }

    // Equivalence: EQH-QUALITY-PROJECTION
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
            let required = if metrics { flags & !0x400 } else { flags };
            let n_ops = usize::from(u16::from_le_bytes([f[12], f[13]]));
            if !matches!(required, 83 | 99 | 147 | 163)
                || (n_ops != 1 && (scan != QualityScan::Metrics || !(2..=3).contains(&n_ops)))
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
            // Preserve the single-M requirement for alignment metrics
            // and the original name-and-quality projection.
            let cigar = v.get(n..n + n_ops * 4)?;
            if n_ops == 1 {
                let word = u32::from_le_bytes(*cigar.first_chunk::<4>()?);
                if word & 15 != 0 || word >> 4 != length as u32 {
                    return None;
                }
            } else if int(4).checked_add(quality_only_span(cigar, length)?)? > limit {
                return None;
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
                let mate_quality = super::BinaryTagCodec::scalar_mate_quality(tags)?;
                let used = data.len() - rest.len();
                let projected = if scan == QualityScan::Alignment {
                    // A zero mapping quality still needs the adapter matcher.
                    if f[9] == 0 {
                        return None;
                    }
                    let mate_length = SAMRecord::checked_mate_length(tags)?;
                    // checked_frame verified [size, fixed, variable, rest].
                    // Strip the size and tags, retaining the fixed header.
                    super::ReadQualityInput::aligned(
                        &data[4..used - tags.len()],
                        mate_length,
                        mate_quality,
                    )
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

    // Equivalence: EQH-QUALITY-PROJECTION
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

    pub(super) fn reserve_output_tags(&mut self, bytes: usize) {
        self.codec.output_reserve = bytes.min(64);
    }
    // Equivalence: EQH-VALIDATION-BATCHES
    pub(super) fn start_validation(&mut self) -> Option<Arc<SAMFileHeader>> {
        if !self.reader.regular_file
            || self.reader.eager
            || self.reader.source.is_some()
            || self.reader.stringency != ValidationStringency::SILENT
            || self.filter.is_some()
            || self.pointers.is_some()
            || !self.reader.factory.supports_validation_batches()
        {
            return None;
        }
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        let header = self.reader.header.clone()?;
        input.start_validation().then(|| {
            self.validation_end = Some(None);
            header
        })
    }

    // Equivalence: EQH-VALIDATION-BATCHES
    // Leave one whole frame for next() to install as its lookahead. A bad
    // reference, a split frame or a malformed length must go through next()
    // itself, before it exposes the preceding record.
    pub(super) fn validation_frames(&mut self, reference: Option<i32>) -> Option<Vec<u8>> {
        let first = self.next.as_ref()?;
        if first
            .getVariableBinaryRepresentation()
            .is_some_and(|b| b.len() > 65536)
            || reference.is_some_and(|index| first.getReferenceIndex().ok() != Some(index))
        {
            return None;
        }
        let BamInput::Sync(input) = &mut self.reader.stream else {
            return None;
        };
        let header = self.reader.header.as_deref()?;
        let valid = |i| {
            i == -1
                || header
                    .getSequenceByIndex(i)
                    .and_then(|s| s.getSequenceName())
                    .is_some()
        };
        let frames = input.takeBuffered(|data| {
            let mut rest = data;
            let mut len = 0;
            let mut count = 0i64;
            while let Some((fixed, _, tail)) = BAMRecordCodec::checked_frame(rest) {
                let index = i32::from_le_bytes(fixed[..4].try_into().unwrap());
                let mate = i32::from_le_bytes(fixed[20..24].try_into().unwrap());
                if !valid(index) || !valid(mate) || reference.is_some_and(|r| r != index) {
                    break;
                }
                len = data.len() - rest.len();
                count += 1;
                if count > 256 {
                    break;
                }
                rest = tail;
            }
            self.ordinal = self.ordinal.wrapping_add((count - 1).max(0));
            Some((len, data[..len].to_vec()))
        });
        Some(frames.unwrap_or_default())
    }

    pub(super) fn warn_validation_end(&mut self) {
        if let (BamInput::Sync(input), Some(Some(cut))) =
            (&mut self.reader.stream, self.validation_end.take())
        {
            // The batches take a whole file only, never the chunks of an index.
            input.warn_about_end(None, cut, None);
        }
    }

    fn read_record(&mut self) -> Result<Option<BAMRecord>> {
        let stream = &mut self.reader.stream;
        if let Some(pointers) = self.pointers.as_mut() {
            while stream.position()? >= self.limit {
                let Some(start) = pointers.next() else {
                    return Ok(None);
                };
                let Some(end) = pointers.next() else {
                    return Err(Error::IllegalArgument(
                        "Expected start and end file pointers".into(),
                    ));
                };
                // `catch (IOException exc) { throw new RuntimeIOException(exc.getMessage(), exc) }`.
                // A damaged index can point in front of the file.
                stream.seek(start).map_err(|e| {
                    if e.raw_os_error().is_none() {
                        return e;
                    }
                    let message = IOUtil::osReason(&e);
                    io::Error::new(
                        e.kind(),
                        RuntimeIOException::withMessageAndCause(message, e),
                    )
                })?;
                self.limit = end;
            }
        }
        let start = match self.reader.source {
            Some(_) => Some(stream.position()?),
            None => None,
        };
        let filename = self.reader.input_file_name.as_deref();
        let decoded = match stream {
            BamInput::Sync(input) => {
                // An empty block ends the whole query, with the chunks that follow.
                let limit = self.pointers.as_ref().map(|chunks| match chunks.len() {
                    0 => self.limit,
                    _ => i64::MAX,
                });
                self.codec
                    .decodeFromBGZF(input, filename, limit, self.validation_end.as_mut())
            }
            BamInput::Async(input) => self.codec.decodeFromCramInput(input.as_mut(), filename),
        };
        let decoded = decoded?;
        if matches!(stream, BamInput::Async(_)) {
            stream.position()?;
        }
        let Some(mut record) = decoded else {
            return Ok(None);
        };
        self.ordinal = self.ordinal.wrapping_add(1);
        record.setValidationStringency(self.reader.stringency);
        if let Some(start) = start {
            let chunk = Chunk::new(start, stream.position()?);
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
    // Equivalence: EQH-BOXED-RECORDS, EQH-PACKED-VALIDATION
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
        // A query validates every record that it decodes, also those that its filter rejects.
        let packed = if self.final_tags {
            Some(LastUse::Whole)
        } else {
            let scan = match (&self.filter, &self.pointers) {
                (None, None) => self.reader.packed_serial_scan,
                (Some(_), Some(_)) => self.reader.packed_interval_queries,
                _ => false,
            };
            (scan
                && policy == ValidationStringency::STRICT
                && !self.reader.eager
                && self.reader.source.is_none()
                && self.reader.factory.supports_read_end_projection())
            .then_some(LastUse::Scalars)
        };
        validate_record(record, policy, self.ordinal, packed)?;
        if self.reader.eager {
            // Preserve errors in the input lookahead, even if the filter will
            // reject the record. Only defer infallible materialization.
            self.deferred_eager = self.filter.is_some()
                && policy == ValidationStringency::SILENT
                && record.canDeferEagerFields()?;
            // The user of a packed scan asks for few fields. Check that the others can
            // be decoded, and leave them. The validation above has looked at all it looks at
            // and has written its messages. Never relax public eager iteration or region queries.
            let packed = self.reader.packed_serial_scan
                && self.filter.is_none()
                && self.pointers.is_none()
                && self.reader.source.is_none()
                && matches!(self.reader.stream, BamInput::Sync(_))
                && record.can_defer_fields(true)?;
            if !self.deferred_eager && !packed {
                if self.reader.eager_scalar_tags && self.filter.is_none() && self.pointers.is_none()
                {
                    record.eager_decode_with_scalar_tags()?;
                } else {
                    record.eagerDecode()?;
                }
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
    pub fn getVirtualFilePointer(&self) -> Result<i64> {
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
        self.next = None;
        self.underlying = None;
    }
}
impl Iterator for BAMFileIterator<'_, '_> {
    type Item = Result<BAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.closed || self.next.is_none() {
            return None;
        }
        self.nextRecord().transpose()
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
