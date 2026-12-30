/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Native creation, detection and loading of linear, interval-tree and Tabix
//! indexes. File creation uses a codec's indexable source so lookahead and
//! BGZF virtual offsets survive header parsing and record decoding.
#![allow(non_snake_case, non_camel_case_types)]

use super::{
    interval::{IntervalIndexCreator, IntervalTreeIndex},
    linear::{LinearIndex, LinearIndexCreator},
    tabix::{TabixFormat, TabixIndex, TabixIndexCreator},
    Block, DynamicIndexCreator, Index, IndexCreator,
};
use crate::htsjdk::{
    samtools::{
        cram::io::InputStreamUtils,
        seekablestream::SeekableFileStream,
        util::{
            file_uri, BlockCompressedInputStream, CloseableIterator, FileExtensions, IteratorError,
            Locatable, LocationAware, RuntimeIOException,
        },
        Defaults, FileTruncatedException, SAMFormatException, SAMSequenceDictionary,
    },
    tribble::{
        readers::{AsciiLineReaderIterator, PositionalBufferedStream},
        util::{local_path, LittleEndianOutputStream, ParsingUtils},
        AbstractFeatureReader, AsciiFeatureCodec, BinaryFeatureCodec, CodecSource, FeatureCodec,
        TribbleException,
    },
};
use flate2::read::MultiGzDecoder;
use std::{
    collections::HashMap,
    fmt,
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum IndexBalanceApproach {
    FOR_SIZE,
    FOR_SEEK_TIME,
}

impl IndexBalanceApproach {
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn values() -> [Self; 2] {
        [Self::FOR_SIZE, Self::FOR_SEEK_TIME]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::FOR_SIZE => "FOR_SIZE",
            Self::FOR_SEEK_TIME => "FOR_SEEK_TIME",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().into_iter().find(|t|t.name()==name)
            .ok_or_else(|| format!("No enum constant htsjdk.tribble.index.IndexFactory.IndexBalanceApproach.{name}"))
    }
}

impl fmt::Display for IndexBalanceApproach {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// IndexFactory.IndexType includes Tabix in addition to both Tribble types.
/// It is exported as FactoryIndexType alongside AbstractIndex's IndexType.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum IndexType {
    LINEAR,
    INTERVAL_TREE,
    TABIX,
}

impl IndexType {
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn values() -> [Self; 3] {
        [Self::LINEAR, Self::INTERVAL_TREE, Self::TABIX]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::LINEAR => "LINEAR",
            Self::INTERVAL_TREE => "INTERVAL_TREE",
            Self::TABIX => "TABIX",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|t| t.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.tribble.index.IndexFactory.IndexType.{name}")
            })
    }
    pub const fn getDefaultBinSize(self) -> i32 {
        match self {
            Self::LINEAR => LinearIndexCreator::DEFAULT_BIN_WIDTH,
            Self::INTERVAL_TREE => IntervalIndexCreator::DEFAULT_FEATURE_COUNT,
            Self::TABIX => -1,
        }
    }
    pub const fn canCreate(self) -> bool {
        // Tabix requires a format and cannot use the generic constructor.
        !matches!(self, Self::TABIX)
    }
    pub const fn getMagicNumber(self) -> i32 {
        match self {
            Self::LINEAR => LinearIndex::MAGIC_NUMBER,
            Self::INTERVAL_TREE => IntervalTreeIndex::MAGIC_NUMBER,
            Self::TABIX => TabixIndex::MAGIC_NUMBER,
        }
    }
    pub const fn getTribbleIndexType(self) -> Option<i32> {
        match self {
            Self::LINEAR => Some(LinearIndex::INDEX_TYPE),
            Self::INTERVAL_TREE => Some(IntervalTreeIndex::INDEX_TYPE),
            Self::TABIX => None,
        }
    }

    /// Read the first two little-endian fields and rewind to the original
    /// position. The factory also accepts forward-only streams.
    pub fn getIndexType(input: &mut (impl Read + Seek + ?Sized)) -> io::Result<Self> {
        let position = input.stream_position().map_err(detection_error)?;
        let mut prefix = [0; 8];
        input.read_exact(&mut prefix).map_err(detection_error)?;
        input
            .seek(SeekFrom::Start(position))
            .map_err(detection_error)?;
        Self::from_prefix(prefix)
    }

    fn from_prefix(prefix: [u8; 8]) -> io::Result<Self> {
        let [a, b, c, d, e, f, g, h] = prefix;
        let magic = i32::from_le_bytes([a, b, c, d]);
        let kind = i32::from_le_bytes([e, f, g, h]);
        Self::values()
            .into_iter()
            .find(|t| {
                t.getMagicNumber() == magic
                    && t.getTribbleIndexType().is_none_or(|code| code == kind)
            })
            .ok_or_else(|| {
                io::Error::other(TribbleException::unableToCreateCorrectIndexType(format!(
                    "Unknown index type.  magic number: 0x{magic:x}; type {kind}"
                )))
            })
    }

    /// Read an already decompressed index including its signature.
    pub fn createIndex(self, input: impl Read) -> io::Result<LoadedIndex> {
        self.create_index(input, false)
    }

    fn create_index(self, input: impl Read, buffered: bool) -> io::Result<LoadedIndex> {
        let result = match self {
            Self::LINEAR => LinearIndex::fromInputStream(input).map(LoadedIndex::Linear),
            Self::INTERVAL_TREE => {
                IntervalTreeIndex::fromInputStream(input).map(LoadedIndex::IntervalTree)
            }
            Self::TABIX => TabixIndex::read_index(input, buffered).map(LoadedIndex::Tabix),
        };
        result.map_err(|e| {
            checked_error(e, |e| {
                TribbleException::withMessageAndCause("Failed to create index from stream.", e)
            })
        })
    }
}
impl fmt::Display for IndexType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

fn detection_error(e: io::Error) -> io::Error {
    checked_error(e, |e| {
        TribbleException::withMessageAndCause("Problem detecting index type", e)
    })
}
fn checked_error(e: io::Error, convert: impl FnOnce(io::Error) -> TribbleException) -> io::Error {
    // IndexFactory catches java.io.IOException. A BGZF reader can also
    // raise unchecked exceptions during detection or later in the payload.
    if e.get_ref().is_some_and(|p| {
        p.is::<crate::htsjdk::tribble::bed::BEDDecodeError>()
            || p.is::<TribbleException>()
            || p.is::<RuntimeIOException>()
            || p.is::<FileTruncatedException>()
            || p.is::<SAMFormatException>()
    }) {
        e
    } else {
        io::Error::other(convert(e))
    }
}

/// Runtime choice of index implementation. Match on the variant for APIs
/// specific to one format, or use the shared Index methods directly.
#[derive(Clone, Debug)]
pub enum LoadedIndex {
    Linear(LinearIndex),
    IntervalTree(IntervalTreeIndex),
    Tabix(TabixIndex),
}
impl LoadedIndex {
    pub const fn getIndexType(&self) -> IndexType {
        match self {
            Self::Linear(_) => IndexType::LINEAR,
            Self::IntervalTree(_) => IndexType::INTERVAL_TREE,
            Self::Tabix(_) => IndexType::TABIX,
        }
    }
    /// Preserve the nullable Java property map on the concrete wrapper.
    pub fn getProperties(&self) -> Option<&[(String, String)]> {
        match self {
            Self::Tabix(_) => None,
            _ => Some(Index::getProperties(self)),
        }
    }
}

macro_rules! dispatch {
    ($index:expr, $method:ident $(, $arg:expr)*) => {
        match $index {
            LoadedIndex::Linear(i)=>Index::$method(i $(,$arg)*),
            LoadedIndex::IntervalTree(i)=>Index::$method(i $(,$arg)*),
            LoadedIndex::Tabix(i)=>Index::$method(i $(,$arg)*),
        }
    }
}
impl Index for LoadedIndex {
    fn getBlocks(&self, chr: &str, start: i32, end: i32) -> io::Result<Vec<Block>> {
        dispatch!(self, getBlocks, chr, start, end)
    }
    fn isCurrentVersion(&self) -> bool {
        dispatch!(self, isCurrentVersion)
    }
    fn getSequenceNames(&self) -> Vec<&str> {
        dispatch!(self, getSequenceNames)
    }
    fn containsChromosome(&self, chr: &str) -> bool {
        dispatch!(self, containsChromosome, chr)
    }
    fn write<W: Write>(&self, output: &mut LittleEndianOutputStream<W>) -> io::Result<()> {
        dispatch!(self, write, output)
    }
    fn writePath(&self, path: impl AsRef<Path>) -> io::Result<()> {
        dispatch!(self, writePath, path)
    }
    fn writeBasedOnFeaturePath(&self, path: impl AsRef<Path>) -> io::Result<()> {
        dispatch!(self, writeBasedOnFeaturePath, path)
    }
    fn getProperties(&self) -> &[(String, String)] {
        dispatch!(self, getProperties)
    }
    fn equalsIgnoreProperties(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Linear(a), Self::Linear(b)) => a.equalsIgnoreProperties(b),
            (Self::IntervalTree(a), Self::IntervalTree(b)) => a.equalsIgnoreProperties(b),
            (Self::Tabix(a), Self::Tabix(b)) => a.equalsIgnoreProperties(b),
            _ => false,
        }
    }
}

type Bgzf = BlockCompressedInputStream<'static>;

// Java's block stream fills the entire requested range. If a subsequent
// member fails during that fill, the exception reaches the current caller.
// The regular Rust Read implementation may defer it until the next call.
struct IndexBgzf(Bgzf);

impl Read for IndexBgzf {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.readBuffer(buf).map(|n| n.max(0) as usize)
    }
}

/// Preserve an ASCII source's virtual file offsets. The standard binary
/// source instead counts the bytes consumed after decompression.
pub trait FactoryCodec: FeatureCodec {
    fn makeFactoryBgzfSource(&self, stream: Bgzf) -> io::Result<Self::IndexableSource<Bgzf>>;
}

trait FromBgzf<C>: Sized {
    fn open(codec: &C, stream: Bgzf) -> io::Result<Self>;
}
impl<C: AsciiFeatureCodec> FromBgzf<C> for AsciiLineReaderIterator<Bgzf> {
    fn open(codec: &C, stream: Bgzf) -> io::Result<Self> {
        codec.makeIndexableSourceFromBgzf(stream)
    }
}
impl<C: BinaryFeatureCodec> FromBgzf<C> for PositionalBufferedStream<Bgzf> {
    fn open(_: &C, stream: Bgzf) -> io::Result<Self> {
        Ok(PositionalBufferedStream::new(stream))
    }
}
impl<C: FeatureCodec> FactoryCodec for C
where
    C::IndexableSource<Bgzf>: FromBgzf<C>,
{
    fn makeFactoryBgzfSource(&self, stream: Bgzf) -> io::Result<Self::IndexableSource<Bgzf>> {
        FromBgzf::open(self, stream)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct IndexFactory;

impl IndexFactory {
    pub const fn new() -> Self {
        Self
    }

    pub fn loadIndex(file: &str) -> io::Result<LoadedIndex> {
        Self::loadIndexWithWrapper(file, None)
    }

    /// The channel wrapper is specific to custom filesystem providers.
    /// Files and file URIs open directly. Legacy URLs use the configured URL helper.
    pub fn loadIndexWithWrapper(
        file: &str,
        wrapper: Option<fn(File) -> File>,
    ) -> io::Result<LoadedIndex> {
        let unable = |e| {
            io::Error::other(TribbleException::unableToReadIndexFile(
                "Unable to read index file",
                file,
                e,
            ))
        };
        let input = ParsingUtils::openResourceStreamWithWrapper(
            file,
            wrapper.unwrap_or(std::convert::identity),
        )
        .map_err(unable)?;
        let bytes: Box<dyn Read> = if file.ends_with(".gz") {
            let decoder = MultiGzDecoder::new(input);
            if decoder.header().is_none() {
                return Err(unable(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Not in GZIP format",
                )));
            }
            Box::new(decoder)
        } else if file.ends_with(FileExtensions::TABIX_INDEX) {
            Box::new(IndexBgzf(BlockCompressedInputStream::new(input)))
        } else {
            Box::new(input)
        };
        Self::loadIndexFromStream(file, bytes)
    }

    /// The raw stream overload consumes an index payload supplied by the
    /// caller. Replay the signature so non-seekable inputs work as well.
    pub fn loadIndexFromStream(_source: &str, input: impl Read) -> io::Result<LoadedIndex> {
        let mut input = BufReader::with_capacity(Defaults::NON_ZERO_BUFFER_SIZE as usize, input);
        let mut prefix = [0; 8];
        input.read_exact(&mut prefix).map_err(detection_error)?;
        let kind = IndexType::from_prefix(prefix)?;
        kind.create_index(Cursor::new(prefix).chain(input), true)
    }

    pub fn writeIndex(index: &impl Index, path: impl AsRef<Path>) -> io::Result<()> {
        index.writeFile(path)
    }

    pub fn createLinearIndex(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
    ) -> io::Result<LinearIndex> {
        Self::createLinearIndexWithBinSize(path, codec, LinearIndexCreator::DEFAULT_BIN_WIDTH)
    }
    pub fn createLinearIndexWithBinSize(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        bin_size: i32,
    ) -> io::Result<LinearIndex> {
        let path = path.as_ref();
        Self::createIndexWithCreator(
            path,
            codec,
            &mut LinearIndexCreator::withBinSize(path, bin_size),
        )
    }

    pub fn createIntervalIndex(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
    ) -> io::Result<IntervalTreeIndex> {
        Self::createIntervalIndexWithFeaturesPerInterval(
            path,
            codec,
            IntervalIndexCreator::DEFAULT_FEATURE_COUNT,
        )
    }
    pub fn createIntervalIndexWithFeaturesPerInterval(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        features: i32,
    ) -> io::Result<IntervalTreeIndex> {
        let path = path.as_ref();
        Self::createIndexWithCreator(
            path,
            codec,
            &mut IntervalIndexCreator::withFeaturesPerInterval(path, features),
        )
    }

    pub fn createDynamicIndex(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
    ) -> io::Result<LoadedIndex> {
        Self::createDynamicIndexWithApproach(path, codec, IndexBalanceApproach::FOR_SEEK_TIME)
    }
    pub fn createDynamicIndexWithApproach(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        approach: IndexBalanceApproach,
    ) -> io::Result<LoadedIndex> {
        let path = path.as_ref();
        Self::createIndexWithCreator(path, codec, &mut DynamicIndexCreator::new(path, approach))
    }

    pub fn createTabixIndex(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        dict: Option<&SAMSequenceDictionary>,
    ) -> io::Result<TabixIndex> {
        let format = codec.getTabixFormat().map_err(io::Error::other)?;
        Self::createTabixIndexWithFormat(path, codec, format, dict)
    }
    pub fn createTabixIndexWithFormat(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        format: TabixFormat,
        dict: Option<&SAMSequenceDictionary>,
    ) -> io::Result<TabixIndex> {
        Self::createIndexWithCreator(
            path,
            codec,
            &mut TabixIndexCreator::withDictionary(dict, format),
        )
    }

    pub fn createIndex(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        kind: IndexType,
    ) -> io::Result<LoadedIndex> {
        Self::createIndexWithDictionary(path, codec, kind, None)
    }
    pub fn createIndexWithDictionary(
        path: impl AsRef<Path>,
        codec: &mut impl FactoryCodec,
        kind: IndexType,
        dict: Option<&SAMSequenceDictionary>,
    ) -> io::Result<LoadedIndex> {
        match kind {
            IndexType::LINEAR => Self::createLinearIndex(path, codec).map(LoadedIndex::Linear),
            IndexType::INTERVAL_TREE => {
                Self::createIntervalIndex(path, codec).map(LoadedIndex::IntervalTree)
            }
            IndexType::TABIX => Self::createTabixIndex(path, codec, dict).map(LoadedIndex::Tabix),
        }
    }

    /// Drive a caller-supplied creator from the same file traversal used by
    /// each built-in overload. A codec can redirect its resource to a separate
    /// data file without changing the path stored in the index metadata.
    pub fn createIndexWithCreator<C: FactoryCodec, I: IndexCreator>(
        input: impl AsRef<Path>,
        codec: &mut C,
        creator: &mut I,
    ) -> io::Result<I::Output> {
        let path = input.as_ref();
        let resource = codec
            .getPathToDataFile(&file_uri(path)?)
            .map_err(io::Error::other)?;
        let actual=local_path(&resource).map_err(|e|io::Error::other(TribbleException::withMessageAndCause(
            "Failed while constructing a FeatureIterator due to a problem converting String to Path", e)))?;
        if AbstractFeatureReader::hasBlockCompressedFileExtension(&actual) {
            let stream = bgzf_input(&actual)?;
            let source = codec.makeFactoryBgzfSource(stream).map_err(header_error)?;
            build(path, &actual, codec, source, creator)
        } else {
            let stream = File::open(&actual).map_err(|_| {
                io::Error::other(TribbleException::featureFileDoesntExist(
                    "Unable to open the input file, most likely the file doesn't exist.",
                    &actual.to_string_lossy(),
                ))
            })?;
            let source = codec
                .makeIndexableSourceFromStream(stream)
                .map_err(header_error)?;
            build(path, &actual, codec, source, creator)
        }
    }

    /// Native stream entry point. Supply an indexable source positioned at
    /// its header. The codec closes the source after the final offset is read.
    pub fn createIndexFromSource<
        C: FeatureCodec,
        S: CodecSource<C> + LocationAware,
        I: IndexCreator,
    >(
        input: impl AsRef<Path>,
        codec: &mut C,
        source: S,
        creator: &mut I,
    ) -> io::Result<I::Output> {
        build(input.as_ref(), input.as_ref(), codec, source, creator)
    }
}

fn bgzf_input(path: &Path) -> io::Result<Bgzf> {
    let failed = |e| {
        io::Error::other(TribbleException::malformedFeatureFileWithCause(
            "Error initializing stream",
            &path.to_string_lossy(),
            e,
        ))
    };
    let mut file = SeekableFileStream::new(path).map_err(failed)?;
    let valid =
        BlockCompressedInputStream::isValidFile(&mut InputStreamUtils::fromSeekable(&mut file))
            .map_err(failed)?;
    if !valid {
        return Err(io::Error::other(TribbleException::malformedFeatureFile(
            "Input file is not in valid block compressed format.",
            &path.to_string_lossy(),
        )));
    }
    Ok(BlockCompressedInputStream::fromSeekable(file))
}

fn header_error(e: io::Error) -> io::Error {
    checked_error(e, |e| {
        TribbleException::invalidHeader(&format!("Error reading header {e}"))
    })
}

// Package-local cursor used by every IndexFactory creator. The blanket
// CloseableTribbleIterator implementation returns this same cursor.
struct FeatureIterator<'a, C: FeatureCodec, S> {
    codec: &'a mut C,
    source: S,
    path: &'a Path,
    cachedPosition: i64,
    nextFeature: Option<C::Record>,
}

impl<'a, C: FeatureCodec, S: CodecSource<C> + LocationAware> FeatureIterator<'a, C, S> {
    fn new(codec: &'a mut C, mut source: S, path: &'a Path) -> io::Result<Self> {
        codec.readHeader(&mut source).map_err(header_error)?;
        let mut cursor = Self {
            codec,
            source,
            path,
            cachedPosition: 0,
            nextFeature: None,
        };
        cursor.readNextFeature()?;
        Ok(cursor)
    }

    #[inline]
    fn readNextFeature(&mut self) -> io::Result<()> {
        // The cached position belongs to the whole group, including skipped
        // lines that decode to null before the first feature.
        self.cachedPosition = self.source.getPosition();
        self.nextFeature = None;
        let path = self.path;
        let failed = |e| {
            checked_error(e, |e| {
                TribbleException::malformedFeatureFileWithCause(
                    "Unable to read a line from the file",
                    &path.to_string_lossy(),
                    e,
                )
            })
        };
        while !self.codec.isDone(&mut self.source).map_err(failed)? {
            self.nextFeature = self.codec.decodeLoc(&mut self.source).map_err(failed)?;
            if self.nextFeature.is_some() {
                break;
            }
        }
        Ok(())
    }
}

impl<C: FeatureCodec, S: CodecSource<C> + LocationAware> Iterator for FeatureIterator<'_, C, S> {
    type Item = io::Result<C::Record>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        // A failing lookahead prevents publication of the previous record.
        let current = self.nextFeature.take();
        match self.readNextFeature() {
            Ok(()) => current.map(Ok),
            Err(e) => Some(Err(e)),
        }
    }
}

impl<C: FeatureCodec, S: CodecSource<C> + LocationAware> CloseableIterator
    for FeatureIterator<'_, C, S>
{
    fn hasNext(&mut self) -> bool {
        self.nextFeature.is_some()
    }

    fn close(&mut self) {
        self.codec.close(&mut self.source);
    }

    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "We cannot remove",
        )))
    }
}

impl<C: FeatureCodec, S: LocationAware> LocationAware for FeatureIterator<'_, C, S> {
    fn getPosition(&self) -> i64 {
        if self.nextFeature.is_some() {
            self.cachedPosition
        } else {
            self.source.getPosition()
        }
    }
}

fn build<C: FeatureCodec, S: CodecSource<C> + LocationAware, I: IndexCreator>(
    input: &Path,
    actual: &Path,
    codec: &mut C,
    source: S,
    creator: &mut I,
) -> io::Result<I::Output> {
    let mut cursor = FeatureIterator::new(codec, source, actual)?;
    let mut visited = HashMap::<String, (i32, i32)>::new();
    let mut last: Option<C::Record> = None;
    let malformed = |message| {
        io::Error::other(TribbleException::malformedFeatureFile(
            message,
            &input.to_string_lossy(),
        ))
    };
    while cursor.hasNext() {
        let position = cursor.getPosition();
        let current = cursor.next().expect("hasNext checked above")?;
        let chr = current
            .getContig()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Feature has no contig"))?;
        let start = current.getStart();
        let end = current.getEnd();
        if let Some(previous) = &last {
            let prior = previous.getContig().unwrap_or("null");
            let prev_start = previous.getStart();
            if prior == chr {
                if start < prev_start {
                    return Err(malformed(format!(
                        "Input file is not sorted by start position. \nWe saw a record with a start of {chr}:{start} after a record with a start of {prior}:{prev_start}")));
                }
            } else if let Some((first, stop)) = visited.get(chr) {
                return Err(malformed(format!(
                    "Input file must have contiguous chromosomes. Saw feature {chr}:{first}-{stop} followed later by {prior}:{prev_start}-{} and then {chr}:{start}-{end}",previous.getEnd())));
            } else {
                visited.insert(chr.to_owned(), (start, end));
            }
        } else {
            visited.insert(chr.to_owned(), (start, end));
        }
        creator.addFeature(&current, position)?;
        last = Some(current);
    }
    let end = cursor.getPosition();
    cursor.close();
    creator.finalizeIndex(end)
}

#[cfg(test)]
mod index_type_tests {
    use super::IndexType;

    #[test]
    fn factory_index_defaults_match_java() {
        for (kind, size, generic) in [
            (IndexType::LINEAR, 8000, true),
            (IndexType::INTERVAL_TREE, 600, true),
            (IndexType::TABIX, -1, false),
        ] {
            assert_eq!(kind.getDefaultBinSize(), size);
            assert_eq!(kind.canCreate(), generic);
        }
    }
}
