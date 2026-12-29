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
//! BGZF decompression with HTSJDK virtual offsets and block-aware reads.
//!
//! A stream can read members before its consumer asks for them, to inflate them
//! on other threads ([`ReadAhead`]). The consumer gets the same bytes, positions
//! and errors as without that, each at the same request.
#![allow(non_snake_case)]

use super::{
    buffered_line_reader::decode_utf8,
    heap_limit, held_messages, input_warnings,
    parallelism::{threads, Ordered},
    zip::InflaterFactory,
    BlockCompressedFilePointerUtil as Pointer, BlockCompressedStreamConstants as C, BlockGunzipper,
    CharacterReads, GZIIndex, LocationAware, RuntimeIOException,
};
use crate::htsjdk::samtools::{
    cram::io::{CramInput, InputStreamUtils},
    seekablestream::{SeekableFileStream, SeekablePathStream, SeekableStream},
    Defaults, FileTruncatedException, SAMException,
};
use java_behavior::stream_buffering::Available;
use std::{
    cell::RefCell,
    fmt,
    fs::File,
    io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

/// Classification of the final BGZF member, without decompressing the file.
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum FileTermination {
    HAS_TERMINATOR_BLOCK,
    HAS_HEALTHY_LAST_BLOCK,
    DEFECTIVE,
}

impl FileTermination {
    pub const fn values() -> [Self; 3] {
        [
            Self::HAS_TERMINATOR_BLOCK,
            Self::HAS_HEALTHY_LAST_BLOCK,
            Self::DEFECTIVE,
        ]
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::HAS_TERMINATOR_BLOCK => "HAS_TERMINATOR_BLOCK",
            Self::HAS_HEALTHY_LAST_BLOCK => "HAS_HEALTHY_LAST_BLOCK",
            Self::DEFECTIVE => "DEFECTIVE",
        }
    }

    pub const fn ordinal(self) -> i32 {
        self as i32
    }

    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().into_iter().find(|value| value.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.util.BlockCompressedInputStream.FileTermination.{name}"))
    }
}

impl fmt::Display for FileTermination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A decompressed member or a deferred input error, corresponding to the
/// protected nested Java class used by the block reader.
#[derive(Debug)]
pub struct DecompressedBlock {
    address: i64,
    bytes: Vec<u8>,
    compressed_size: i32,
    exception: Option<io::Error>,
    /// Held for more than [`LARGEST_BUFFER`] bytes.
    reserved: Option<heap_limit::Reserved>,
    /// `bytes` ends early, in a line that the JVM has no memory for.
    cut_line: bool,
    /// The data were shorter than stated. In Java, those of the block before can follow.
    short: bool,
}

impl DecompressedBlock {
    pub fn new(address: i64, bytes: Vec<u8>, compressed_size: i32) -> Self {
        Self {
            address,
            bytes,
            compressed_size,
            exception: None,
            reserved: None,
            cut_line: false,
            short: false,
        }
    }

    pub fn withException(address: i64, compressed_size: i32, exception: io::Error) -> Self {
        Self {
            address,
            bytes: Vec::new(),
            compressed_size,
            exception: Some(exception),
            reserved: None,
            cut_line: false,
            short: false,
        }
    }

    fn next_address(&self) -> i64 {
        self.address + i64::from(self.compressed_size)
    }

    /// The virtual position behind `offset` bytes of the data.
    fn file_pointer(&self, offset: usize) -> Result<i64, String> {
        let (address, within) = if offset > 0 && offset == self.bytes.len() {
            (self.next_address(), 0)
        } else {
            (self.address, offset as i32)
        };
        Pointer::makeFilePointer(address, within)
    }
}

enum Source<'a> {
    File(Box<dyn SeekableStream + 'a>),
    Stream(Box<dyn CramInput + 'a>),
    Closed,
}

impl Source<'_> {
    fn name(&self) -> &str {
        match self {
            Self::File(file) => file.getSource().unwrap_or("null"),
            _ => "data stream",
        }
    }

    fn read_bytes(&mut self, dst: &mut [u8], start: usize, length: usize) -> io::Result<usize> {
        let mut total = 0;
        while total < length {
            let offset = (start + total) as i32;
            let remaining = (length - total) as i32;
            let n = match self {
                Self::File(file) => file.readRange(dst, offset, remaining)?,
                Self::Stream(stream) => stream.read_range(dst, offset, remaining)?,
                Self::Closed => break,
            };
            if n <= 0 {
                break;
            }
            if n > remaining {
                return Err(io::Error::new(ErrorKind::InvalidData, "Invalid read count"));
            }
            total += n as usize;
        }
        Ok(total)
    }
}

/// What the framing of a member tells. The compressed bytes of a `Member` are in
/// `State::compressed`: its address, length and ISIZE.
enum WireBlock {
    Ready(DecompressedBlock),
    Member(i64, usize, usize),
}

/// A member on its way through the pool. It owns its data, so that only the
/// reader touches the file.
#[derive(Default)]
struct InflateJob {
    address: i64,
    length: usize,
    wire: Vec<u8>,
    bytes: Vec<u8>,
    exact: bool,
    check_crc: bool,
    _counted: Counted,
}

/// The number of `InflateJob`s in the process. They hold up to 128 KiB each, and a
/// merge can have hundreds of streams.
static JOBS: AtomicUsize = AtomicUsize::new(0);
struct Counted;
impl Default for Counted {
    fn default() -> Self {
        JOBS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for Counted {
    fn drop(&mut self) {
        JOBS.fetch_sub(1, Ordering::Relaxed);
    }
}

// Equivalence: EQH-BLOCKS-AHEAD
/// The members between the last one that the consumer got and the cursor of the
/// file: first those in `jobs`, then `next`.
#[derive(Default)]
struct ReadAhead {
    /// Whether to give members to the pool.
    parallel: bool,
    jobs: Ordered<InflateJob>,
    /// A member that is not for the pool, or the end or an error in place of one.
    next: Option<io::Result<WireBlock>>,
    /// Buffers of finished jobs.
    spare: Vec<InflateJob>,
    /// The end of the last member that the consumer asked for, also if it was
    /// damaged. The cursor would be here without reading ahead.
    consumed: i64,
}

impl ReadAhead {
    /// Every stream may have one job. The rest is for those that come first.
    fn has_room(&self) -> bool {
        let another = self.jobs.is_empty() || JOBS.load(Ordering::Relaxed) < 64 * threads();
        !self.jobs.is_full() && (another || !self.spare.is_empty())
    }
}

impl InflateJob {
    /// Only libdeflate runs here, and only a complete member of the stated size
    /// counts. The reader decodes everything else itself.
    // Equivalence: EQH-VALIDATION-BATCHES
    fn run(mut self) -> Self {
        self.exact = false;
        #[cfg(feature = "libdeflate")]
        {
            use super::zip::LibdeflateInflater;
            thread_local! {
                static DECODER: RefCell<LibdeflateInflater> =
                    RefCell::new(LibdeflateInflater::new(true));
            }
            let deflate = &self.wire[C::BLOCK_HEADER_LENGTH..self.length - C::BLOCK_FOOTER_LENGTH];
            self.exact = DECODER.with_borrow_mut(|decoder| {
                matches!(decoder.nativeBlock(deflate, &mut self.bytes), Some(Ok(n)) if n == self.bytes.len())
            });
        }
        // See EQH-VALIDATION-BATCHES
        // A mismatch still runs the ordinary decoder on the reader: it
        // owns the error, the current buffer and any short-member suffix.
        if self.exact && self.check_crc {
            let footer = self.length - C::BLOCK_FOOTER_LENGTH;
            self.exact =
                self.wire[footer..footer + 4] == crc32fast::hash(&self.bytes).to_le_bytes();
        }
        self
    }
}

struct State<'a> {
    source: Source<'a>,
    gunzipper: BlockGunzipper,
    allow_inflate: bool,
    validation_crc: bool,
    native: bool,
    ahead: ReadAhead,
    compressed: Vec<u8>,
    stream_offset: i64,
    current: Option<DecompressedBlock>,
    /// What stopped the last call of `Read::read`, if that has given some bytes.
    pending: Option<io::Error>,
    offset: usize,
    spare: Vec<u8>,
    /// The data is text. All bytes behind an overstated ISIZE are zeros, and
    /// become a part of one line.
    lines: bool,
    /// A bulk read that fails gives nothing, see [`BlockCompressedInputStream::failingWhole`].
    whole: bool,
    /// See `refuse_large_members`.
    small: bool,
    /// The last member had no content, as the one that ends a file.
    last_empty: bool,
    /// A block was `short`.
    short: bool,
    /// A block was cut or damaged, and nobody was told. HTSJDK does so with the block behind
    /// the header of a BAM file.
    dropped_error: bool,
}

/// Larger buffers are not kept for later blocks.
const LARGEST_BUFFER: usize = 1 << 16;
/// Zeros that a reader of lines gets before the memory runs out. They fill its
/// buffers, so that it returns all lines in front.
const START_OF_LINE: usize = 1 << 20;

fn recycled(bytes: Vec<u8>) -> Vec<u8> {
    if bytes.capacity() > LARGEST_BUFFER {
        return Vec::new();
    }
    bytes
}

impl State<'_> {
    fn end_of_block(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|b| b.bytes.len() == self.offset)
    }

    fn at_end(&self) -> bool {
        let current = self.current.as_ref();
        current.is_some_and(|block| block.compressed_size == 0)
    }

    fn available(&mut self) -> io::Result<usize> {
        if let Some(error) = self.pending.take() {
            return Err(error);
        }
        if self.current.is_none() || self.end_of_block() {
            if self.current.as_ref().is_some_and(|b| b.cut_line) {
                return Err(heap_limit::exhausted());
            }
            self.load_block(true)?;
        }
        Ok(self.remaining().len())
    }

    /// The current member and the place in it, or the next one behind its end. None at the end
    /// of the input. An empty member is not the end.
    fn decoded_member(&mut self) -> io::Result<Option<(&[u8], &mut usize)>> {
        self.available()?;
        let block = self.current.as_ref().filter(|b| b.compressed_size != 0);
        Ok(block.map(|b| (b.bytes.as_slice(), &mut self.offset)))
    }

    fn remaining(&self) -> &[u8] {
        self.current
            .as_ref()
            .map_or(&[], |b| &b.bytes[self.offset..])
    }

    fn load_block(&mut self, check_error: bool) -> io::Result<()> {
        let mut block = self.process_next_block()?;
        self.offset = 0;
        self.short |= block.short;
        let error = block.exception.take();
        if block.compressed_size > 0 {
            self.last_empty = block.bytes.is_empty();
        }
        self.current = Some(block);
        self.dropped_error |= error.is_some() && !check_error;
        if let (true, Some(error)) = (check_error, error) {
            return Err(error);
        }
        Ok(())
    }

    fn read_member(&mut self) -> io::Result<WireBlock> {
        use WireBlock::Ready;
        let address = self.stream_offset;
        self.compressed.resize(C::MAX_COMPRESSED_BLOCK_SIZE, 0);
        let header = match self
            .source
            .read_bytes(&mut self.compressed, 0, C::BLOCK_HEADER_LENGTH)
        {
            Ok(n) => n,
            Err(e) => return Ok(Ready(DecompressedBlock::withException(address, 0, e))),
        };
        self.stream_offset += header as i64;
        if header == 0 {
            return Ok(Ready(DecompressedBlock::new(address, Vec::new(), 0)));
        }
        if header != C::BLOCK_HEADER_LENGTH {
            return Ok(Ready(DecompressedBlock::withException(
                address,
                header as i32,
                RuntimeIOException::checked(
                    ErrorKind::UnexpectedEof,
                    format!(
                        "{}{}",
                        BlockCompressedInputStream::INCORRECT_HEADER_SIZE_MSG,
                        self.source.name()
                    ),
                ),
            )));
        }
        let length = block_length(&self.compressed);
        if !(C::BLOCK_HEADER_LENGTH..=self.compressed.len()).contains(&length) {
            return Ok(Ready(DecompressedBlock::withException(
                address,
                length as i32,
                RuntimeIOException::checked(
                    ErrorKind::InvalidData,
                    format!(
                        "{}{length} for {}",
                        BlockCompressedInputStream::UNEXPECTED_BLOCK_LENGTH_MSG,
                        self.source.name()
                    ),
                ),
            )));
        }
        let body = match self
            .source
            .read_bytes(&mut self.compressed, header, length - header)
        {
            Ok(n) => n,
            Err(e) => return Ok(Ready(DecompressedBlock::withException(address, 0, e))),
        };
        self.stream_offset += body as i64;
        if body != length - header {
            return Ok(Ready(DecompressedBlock::withException(
                address,
                length as i32,
                io::Error::new(
                    ErrorKind::UnexpectedEof,
                    FileTruncatedException::withMessage(format!(
                        "{}{}",
                        BlockCompressedInputStream::PREMATURE_END_MSG,
                        self.source.name()
                    )),
                ),
            )));
        }

        let size = i32::from_le_bytes(self.compressed[length - 4..length].try_into().unwrap());
        if size < 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                RuntimeIOException::withMessage(format!(
                    "{} has invalid uncompressedLength: {size}",
                    self.source.name()
                )),
            ));
        }
        // HotSpot refuses arrays of the two largest sizes without trying.
        if size > i32::MAX - 2 {
            return Err(io::Error::new(
                ErrorKind::OutOfMemory,
                SAMException::withClassName(
                    "java.lang.OutOfMemoryError",
                    "Requested array size exceeds VM limit",
                ),
            ));
        }
        if self.small && size as usize > LARGEST_BUFFER {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(WireBlock::Member(address, length, size as usize))
    }

    /// Decode where HTSJDK does: in the array of the current block if it has
    /// the right size, otherwise in a new one. If this fails, the current
    /// block stays, and the next read continues behind the damaged member.
    /// A size that the JVM has no memory for fails before the member is
    /// decoded. Otherwise it is allocated only if the member is accepted.
    #[allow(clippy::too_many_arguments)]
    fn inflate_serial(
        current: &mut Option<DecompressedBlock>,
        spare: &mut Vec<u8>,
        gunzipper: &mut BlockGunzipper,
        wire: &[u8],
        address: i64,
        length: usize,
        size: usize,
        lines: bool,
    ) -> io::Result<DecompressedBlock> {
        let mut block = DecompressedBlock::new(address, Vec::new(), length as i32);
        let same_size = |old: &&mut DecompressedBlock| !old.cut_line && old.bytes.len() == size;
        if let Some(old) = current.as_mut().filter(same_size) {
            block.short = gunzipper.unzip(&mut old.bytes, wire, length)? < size;
            block.bytes = std::mem::take(&mut old.bytes);
            block.reserved = old.reserved.take();
            return Ok(block);
        }
        if size > LARGEST_BUFFER {
            block.reserved = Some(heap_limit::reserve(size)?);
        }
        let held = size.min(BlockGunzipper::largest(length));
        if spare.capacity() < held {
            heap_limit::zeroed(spare, held)?;
        }
        spare.resize(held, 0);
        // What an earlier block left in the buffer matters only behind the
        // data of a member with an overstated ISIZE.
        if gunzipper.unzip(spare, wire, length)? < size {
            block.short = true;
            block.cut_line = lines && size > LARGEST_BUFFER && !heap_limit::holds_line(size);
            let size = if block.cut_line {
                size.min(held + START_OF_LINE)
            } else {
                size
            };
            heap_limit::zeroed(spare, size)?;
            gunzipper.unzip(spare, wire, length)?;
        }
        block.bytes = std::mem::take(spare);
        if let Some(old) = current {
            *spare = recycled(std::mem::take(&mut old.bytes));
        }
        Ok(block)
    }

    fn finish_read(&mut self, member: WireBlock) -> io::Result<DecompressedBlock> {
        match member {
            WireBlock::Ready(block) => Ok(block),
            WireBlock::Member(address, length, size) => Self::inflate_serial(
                &mut self.current,
                &mut self.spare,
                &mut self.gunzipper,
                &self.compressed,
                address,
                length,
                size,
                self.lines,
            ),
        }
    }

    // Equivalence: EQH-BLOCKS-AHEAD
    /// The next member for the consumer.
    fn process_next_block(&mut self) -> io::Result<DecompressedBlock> {
        if self.ahead.parallel {
            self.inflate_ahead();
        }
        let Some(mut job) = self.ahead.jobs.take() else {
            let next = self.ahead.next.take();
            let member = next.unwrap_or_else(|| self.read_member());
            self.ahead.consumed = self.stream_offset;
            return self.finish_read(member?);
        };
        self.ahead.consumed = job.address + job.length as i64;
        // Fall back in order for bad DEFLATE or ISIZE. The serial path
        // decides what a damaged member yields, checks CRCs and performs any
        // rejection callback exactly once.
        let result = if job.exact && self.allow_inflate {
            let old = self.current.take().map(|b| b.bytes).unwrap_or_default();
            let bytes = std::mem::replace(&mut job.bytes, recycled(old));
            Ok(DecompressedBlock::new(
                job.address,
                bytes,
                job.length as i32,
            ))
        } else {
            Self::inflate_serial(
                &mut self.current,
                &mut self.spare,
                &mut self.gunzipper,
                &job.wire,
                job.address,
                job.length,
                job.bytes.len(),
                self.lines,
            )
        };
        self.ahead.spare.push(job);
        result
    }

    // Equivalence: EQH-BLOCKS-AHEAD
    /// Fill the pool with members. Stop at the end of the file, an error, an
    /// empty member and any framing that the serial decoder should judge.
    fn inflate_ahead(&mut self) {
        while self.ahead.next.is_none() && self.ahead.has_room() {
            let (address, length, size) = match self.read_member() {
                Ok(WireBlock::Member(address, length, size))
                    if self.allow_inflate
                        && (1..=65536).contains(&size)
                        && length > C::BLOCK_HEADER_LENGTH + C::BLOCK_FOOTER_LENGTH
                        && self.compressed[..4] == C::GZIP_BLOCK_PREAMBLE[..4]
                        && self.compressed[10..12] == C::GZIP_XLEN.to_le_bytes()
                        && !self.gunzipper.is_stricter(&self.compressed[..length]) =>
                {
                    (address, length, size)
                }
                other => {
                    self.ahead.next = Some(other);
                    return;
                }
            };
            let mut job = self.ahead.spare.pop().unwrap_or_default();
            std::mem::swap(&mut job.wire, &mut self.compressed);
            job.check_crc = self.validation_crc;
            job.address = address;
            job.length = length;
            job.bytes.resize(size, 0);
            self.ahead.jobs.submit(move || job.run());
        }
    }

    // Equivalence: EQH-BLOCKS-AHEAD
    /// Forget what was read ahead. The caller has set the cursor.
    fn stop_reading_ahead(&mut self) {
        self.ahead = ReadAhead {
            consumed: self.stream_offset,
            ..ReadAhead::default()
        };
    }

    fn eof(&self) -> io::Result<bool> {
        if let (Source::File(file), Some(block)) = (&self.source, &self.current) {
            return Ok(file.eof()?
                || file.length()? - block.next_address() == C::EMPTY_GZIP_BLOCK.len() as i64);
        }
        Ok(false)
    }
}

/// The place behind all empty blocks that start at `at`. They hold nothing that could be missing.
fn behind_empty_blocks(source: Option<&str>, mut at: i64, end: i64) -> i64 {
    const LENGTH: i64 = C::EMPTY_GZIP_BLOCK.len() as i64;
    // Another handle, so that the reader stays where it is
    let path = source.map(Path::new).filter(|path| path.is_file());
    let Some(Ok(file)) = path.map(std::fs::File::open) else {
        return if end - at == LENGTH { end } else { at };
    };
    let mut file = io::BufReader::new(file);
    let mut block = [0; LENGTH as usize];
    if file.seek(io::SeekFrom::Start(at as u64)).is_ok() {
        while file.read_exact(&mut block).is_ok() && block == C::EMPTY_GZIP_BLOCK {
            at += LENGTH;
        }
    }
    at
}

fn block_length(bytes: &[u8]) -> usize {
    let i = C::BLOCK_LENGTH_OFFSET;
    usize::from(u16::from_le_bytes([bytes[i], bytes[i + 1]])) + 1
}

/// A forward-only reader when constructed from an ordinary byte stream.
/// Use open, fromFile or fromSeekable to enable virtual seeks. A custom
/// SeekableStream may supply random access to a remote resource.
pub struct BlockCompressedInputStream<'a> {
    // CramInput::available_bytes takes a shared reference. Checking BGZF
    // availability can itself require a blocking read and decompression.
    state: RefCell<State<'a>>,
}

impl<'a> BlockCompressedInputStream<'a> {
    pub const INCORRECT_HEADER_SIZE_MSG: &'static str = "Incorrect header size for file: ";
    pub const UNEXPECTED_BLOCK_LENGTH_MSG: &'static str = "Unexpected compressed block length: ";
    pub const PREMATURE_END_MSG: &'static str = "Premature end of file: ";
    pub const CANNOT_SEEK_STREAM_MSG: &'static str = "Cannot seek a position for a non-file stream";
    pub const CANNOT_SEEK_CLOSED_STREAM_MSG: &'static str =
        "Cannot seek a position for a closed stream";
    pub const INVALID_FILE_PTR_MSG: &'static str = "Invalid file pointer: ";

    fn from_source(source: Source<'a>, factory: InflaterFactory) -> Self {
        Self {
            state: RefCell::new(State {
                source,
                gunzipper: BlockGunzipper::withInflaterFactory(factory),
                allow_inflate: factory.supports_parallel_inflate(),
                validation_crc: false,
                native: factory.supports_parallel_inflate() && factory.rejectedBlock().is_none(),
                ahead: ReadAhead::default(),
                compressed: Vec::new(),
                stream_offset: 0,
                current: None,
                pending: None,
                offset: 0,
                spare: Vec::new(),
                lines: false,
                whole: false,
                small: false,
                last_empty: false,
                short: false,
                dropped_error: false,
            }),
        }
    }

    /// For a thread that reads ahead of the reader whose errors count: fail at a member that states
    /// more than BGZF allows, before its size takes a part of the heap.
    pub(in crate::htsjdk::samtools) fn refuse_large_members(&mut self) {
        self.state.get_mut().small = true;
    }

    /// For a reader of lines, which can run out of memory after it got a block
    /// with an overstated ISIZE.
    pub(in crate::htsjdk) fn forLines(mut self) -> Self {
        self.state.get_mut().lines = true;
        self
    }

    /// `available()` as a reader of characters above this stream sees it. It takes an IOException
    /// for nothing available.
    pub(in crate::htsjdk::samtools) fn available_to_text(&self) -> io::Result<usize> {
        match self.available() {
            Err(e) if RuntimeIOException::is_checked(&e) => Ok(0),
            result => Ok(result?.max(0) as usize),
        }
    }

    /// For a buffer that HTSJDK fills with `read(byte[], int, int)`. If such a request meets a
    /// damaged member, all of it fails, and what it had copied by then is lost.
    pub(in crate::htsjdk) fn failingWhole(mut self) -> Self {
        self.state.get_mut().whole = true;
        self
    }

    pub fn new(reader: impl Read + 'a) -> Self {
        Self::withBuffering(reader, true)
    }

    pub fn withBuffering(reader: impl Read + 'a, allow_buffering: bool) -> Self {
        Self::withOptions(
            reader,
            allow_buffering,
            BlockGunzipper::getDefaultInflaterFactory(),
        )
    }

    pub fn withInflaterFactory(reader: impl Read + 'a, factory: InflaterFactory) -> Self {
        Self::withOptions(reader, true, factory)
    }

    pub fn withOptions(
        reader: impl Read + 'a,
        allow_buffering: bool,
        factory: InflaterFactory,
    ) -> Self {
        if allow_buffering {
            let buffered = BufReader::with_capacity(128 * 1024, reader);
            Self::from_source(
                Source::Stream(Box::new(InputStreamUtils::fromReader(buffered))),
                factory,
            )
        } else {
            Self::from_source(
                Source::Stream(Box::new(InputStreamUtils::fromReader(reader))),
                factory,
            )
        }
    }

    /// Use an existing input directly, retaining its read and close semantics.
    pub fn fromCramInput(stream: impl CramInput + 'a) -> Self {
        Self::from_source(
            Source::Stream(Box::new(stream)),
            BlockGunzipper::getDefaultInflaterFactory(),
        )
    }

    /// Java Path constructor.
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self::fromSeekable(SeekablePathStream::new(path)?))
    }

    /// Java File constructor.
    pub fn fromFile(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::fromFileWithInflaterFactory(path, BlockGunzipper::getDefaultInflaterFactory())
    }

    pub fn fromFileWithInflaterFactory(
        path: impl AsRef<Path>,
        factory: InflaterFactory,
    ) -> io::Result<Self> {
        Ok(Self::fromSeekableWithInflaterFactory(
            SeekableFileStream::new(path)?,
            factory,
        ))
    }

    pub fn fromSeekable(stream: impl SeekableStream + 'a) -> Self {
        Self::fromSeekableWithInflaterFactory(stream, BlockGunzipper::getDefaultInflaterFactory())
    }

    pub fn fromSeekableWithInflaterFactory(
        stream: impl SeekableStream + 'a,
        factory: InflaterFactory,
    ) -> Self {
        Self::from_source(Source::File(Box::new(stream)), factory)
    }

    pub fn setCheckCrcs(&mut self, check: bool) {
        let state = self.state.get_mut();
        state.gunzipper.setCheckCrcs(check);
        state.validation_crc = check;
        if check {
            state.allow_inflate = false;
        }
    }

    // Equivalence: EQH-BLOCKS-AHEAD
    /// From here to the next seek, inflate members on other threads before they are
    /// needed. For a regular file only: reading ahead could block on another one.
    pub(in crate::htsjdk) fn start_inflate(&mut self) {
        let state = self.state.get_mut();
        state.ahead.parallel =
            state.allow_inflate && matches!(state.source, Source::File(_)) && threads() > 1;
    }

    // Equivalence: EQH-VALIDATION-BATCHES
    // Called only for the full pass over a regular BAM, after CRC checks
    // were enabled and before any member could have been submitted.
    pub(in crate::htsjdk::samtools) fn start_validation(&mut self) -> bool {
        let state = self.state.get_mut();
        if !state.validation_crc || !state.native || !state.ahead.jobs.is_empty() {
            return false;
        }
        state.allow_inflate = true;
        self.start_inflate();
        true
    }

    /// Number of unread bytes in the current block. If exhausted, load one block.
    pub fn available(&self) -> io::Result<i32> {
        Ok(self.state.borrow_mut().available()? as i32)
    }

    /// Whether some data can depend on the block that was read before them.
    pub(in crate::htsjdk::samtools) fn depends_on_order(&self) -> bool {
        self.state.borrow().short
    }

    // Equivalence: EQH-CRAM-PIECES
    /// What the system says about the open file, if there is one.
    pub(in crate::htsjdk::samtools) fn file_metadata(&self) -> Option<std::fs::Metadata> {
        match &self.state.borrow().source {
            Source::File(file) => file.as_ref().file_metadata(),
            _ => None,
        }
    }

    /// Unread bytes of the current member. Never load another one.
    pub(in crate::htsjdk::samtools) fn buffered(&self) -> usize {
        self.state.borrow().remaining().len()
    }

    /// For a reader that takes the current position for the end of the data and
    /// never asks again. HTSJDK says nothing if data are missing or left over.
    /// The name is that of the regular file behind a stream. `cut`: the last
    /// item was not complete. `limit`: where an index lets the reading end. What
    /// lies behind it is not missing.
    pub(in crate::htsjdk::samtools) fn warn_about_end(
        &mut self,
        name: Option<&str>,
        cut: bool,
        limit: Option<i64>,
    ) {
        let state = self.state.get_mut();
        let next = state.current.as_ref().map(DecompressedBlock::next_address);
        let more = match &state.source {
            Source::File(file) => file.length().is_ok_and(|end| {
                next.map(|at| behind_empty_blocks(file.getSource(), at, end))
                    .is_some_and(|at| at < end && limit.is_none_or(|limit| at << 16 < limit))
            }),
            // Without a file, waiting for more could block for ever.
            Source::Stream(_) if name.is_none() => false,
            Source::Stream(_) => loop {
                match state.available() {
                    Ok(0) if state.at_end() => break false,
                    Ok(0) => {}
                    _ => break true,
                }
            },
            Source::Closed => return,
        };
        let problem = if state.dropped_error {
            "has a cut or damaged compressed block. Its reads are missing."
        } else if cut {
            "ends inside a record. It is probably truncated."
        } else if more && limit.is_some() {
            "has an empty compressed block in the middle. Records behind it are missing, although the index names them."
        } else if more {
            "goes on behind an empty compressed block. Nothing from there on was read."
        } else if !state.last_empty {
            "has no empty compressed block at its end. It is probably truncated."
        } else {
            return;
        };
        input_warnings::warn(name.unwrap_or_else(|| state.source.name()), problem);
    }

    /// Whether the last block was that behind the end of the input, and not an empty one before it.
    pub(in crate::htsjdk::samtools) fn at_end(&self) -> bool {
        self.state.borrow().at_end()
    }

    pub(super) fn is_empty_member(&self) -> bool {
        let state = self.state.borrow();
        let current = state.current.as_ref();
        current.is_some_and(|b| b.bytes.is_empty() && b.compressed_size > 0)
    }

    /// The address behind the current member.
    pub(super) fn member_end(&self) -> Option<i64> {
        let state = self.state.borrow();
        let current = state.current.as_ref();
        current.map(|b| b.address + b.compressed_size as i64)
    }

    pub fn endOfBlock(&self) -> bool {
        self.state.borrow().end_of_block()
    }

    /// Consume a complete prefix of the current decoded block. A miss leaves
    /// the cursor untouched and never loads the next member. Commit before
    /// returning a view so a consumer error cannot rewind the stream.
    pub(in crate::htsjdk) fn takeBuffered<'b, T>(
        &'b mut self,
        select: impl FnOnce(&'b [u8]) -> Option<(usize, T)>,
    ) -> Option<T> {
        self.take_buffered_prefix(select).map(|(value, _, _)| value)
    }

    /// Return the post-read virtual position while a view of the consumed
    /// bytes is still borrowed. Tabix can then filter before copying a line.
    pub(in crate::htsjdk) fn takeBufferedWithPointer<'b, T>(
        &'b mut self,
        select: impl FnOnce(&'b [u8]) -> Option<(usize, T)>,
    ) -> Option<(T, i64)> {
        // If the end of the member has a pointer, so has every place in 64 KiB. Without one the
        // ordinary path says so.
        let block = self.state.get_mut().current.as_ref()?;
        Pointer::makeFilePointer(block.next_address(), 0).ok()?;
        let (value, block, offset) = self.take_buffered_prefix(select)?;
        Some((value, block.file_pointer(offset).ok()?))
    }

    fn take_buffered_prefix<'b, T>(
        &'b mut self,
        select: impl FnOnce(&'b [u8]) -> Option<(usize, T)>,
    ) -> Option<(T, &'b DecompressedBlock, usize)> {
        let state = self.state.get_mut();
        let block = state.current.as_ref()?;
        // Leave oversized, nonstandard members to the ordinary Read path.
        if block.bytes.len() > 1 << 16 {
            return None;
        }
        let remaining = block.bytes.get(state.offset..)?;
        let (length, value) = select(remaining)?;
        if length > remaining.len() {
            return None;
        }
        state.offset += length;
        Some((value, block, state.offset))
    }

    pub fn close(&mut self) -> io::Result<()> {
        let state = self.state.get_mut();
        match &mut state.source {
            Source::File(file) => file.close()?,
            Source::Stream(stream) => stream.close_input()?,
            Source::Closed => {}
        }
        state.ahead = ReadAhead::default();
        state.source = Source::Closed;
        state.pending = None;
        state.current = None;
        state.compressed = Vec::new();
        Ok(())
    }

    /// An unsigned byte, or -1 at EOF.
    pub fn read(&mut self) -> io::Result<i32> {
        let state = self.state.get_mut();
        if state.available()? == 0 {
            return Ok(-1);
        }
        let byte = state.remaining()[0];
        state.offset += 1;
        Ok(i32::from(byte))
    }

    pub fn readBuffer(&mut self, dst: &mut [u8]) -> io::Result<i32> {
        let length = i32::try_from(dst.len())
            .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "Buffer too large"))?;
        self.readRange(dst, 0, length)
    }

    /// HTSJDK attempts to fill the requested range across block boundaries.
    pub fn readRange(&mut self, dst: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        let state = self.state.get_mut();
        let mut count = 0;
        while count < length {
            let available = state.available()?;
            if available == 0 {
                return Ok(if count == 0 { -1 } else { count });
            }
            let take = available.min((length - count) as usize);
            let start = i64::from(offset) + i64::from(count);
            let target = usize::try_from(start)
                .ok()
                .and_then(|start| dst.get_mut(start..))
                .and_then(|slice| slice.get_mut(..take))
                .ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidInput, "ArrayIndexOutOfBoundsException")
                })?;
            target.copy_from_slice(&state.remaining()[..take]);
            state.offset += take;
            count += take as i32;
        }
        Ok(count)
    }

    /// Decode UTF-8 lines separated by CR, LF or CRLF, including separators
    /// spanning two BGZF members. HTSJDK prefetches at a block-ending newline.
    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        let state = self.state.get_mut();
        if state.available()? == 0 {
            return Ok(None);
        }
        let mut line = Vec::new();
        loop {
            let bytes = state.remaining();
            if let Some(i) = memchr::memchr2(b'\r', b'\n', bytes) {
                let cr = bytes[i] == b'\r';
                line.extend_from_slice(&bytes[..i]);
                state.offset += i + 1;
                if state.available()? > 0 && cr && state.remaining()[0] == b'\n' {
                    state.offset += 1;
                    state.available()?;
                }
                break;
            }
            line.extend_from_slice(bytes);
            state.offset += bytes.len();
            if state.available()? == 0 {
                break;
            }
        }
        Ok(Some(decode_utf8(line)))
    }

    /// Seek by a compressed block address in bits 16..63 and an offset in bits 0..15.
    pub fn seek(&mut self, position: i64) -> io::Result<()> {
        self.seek_with_cache(position, true)
    }

    // Equivalence: EQH-BLOCKS-AHEAD
    pub(super) fn seek_with_cache(&mut self, position: i64, reuse_current: bool) -> io::Result<()> {
        let state = self.state.get_mut();
        let file = match &mut state.source {
            Source::Closed => return Err(io::Error::other(Self::CANNOT_SEEK_CLOSED_STREAM_MSG)),
            Source::Stream(_) => return Err(io::Error::other(Self::CANNOT_SEEK_STREAM_MSG)),
            Source::File(file) => file,
        };
        let address = Pointer::getBlockAddress(position);
        let within = Pointer::getBlockOffset(position) as usize;
        let cached = state
            .current
            .as_ref()
            .filter(|b| reuse_current && b.address == address);
        let available = if let Some(block) = cached {
            let available = block.bytes.len();
            // Java leaves the file where it is.
            if state.stream_offset != state.ahead.consumed {
                file.seek(state.ahead.consumed)?;
                state.stream_offset = state.ahead.consumed;
            }
            state.stop_reading_ahead();
            available
        } else {
            file.seek(address)?;
            state.pending = None;
            state.stream_offset = address;
            state.stop_reading_ahead();
            // Java's direct nextBlock call during seek bypasses the normal
            // deferred exception check before calling available().
            state.load_block(false)?;
            state.available()?
        };
        if within > available || (within == available && !state.eof()?) {
            return Err(RuntimeIOException::checked(
                ErrorKind::InvalidInput,
                format!(
                    "{}{position} for {}",
                    Self::INVALID_FILE_PTR_MSG,
                    state.source.name()
                ),
            ));
        }
        state.pending = None;
        state.offset = within;
        Ok(())
    }

    /// Go to the member at `address`. The next request loads it, and this one only.
    pub(super) fn restart_at(&mut self, address: i64) -> io::Result<()> {
        let state = self.state.get_mut();
        let file = match &mut state.source {
            Source::Closed => return Err(io::Error::other(Self::CANNOT_SEEK_CLOSED_STREAM_MSG)),
            Source::Stream(_) => return Err(io::Error::other(Self::CANNOT_SEEK_STREAM_MSG)),
            Source::File(file) => file,
        };
        file.seek(address)?;
        state.stream_offset = address;
        state.stop_reading_ahead();
        state.pending = None;
        state.current = None;
        state.offset = 0;
        Ok(())
    }

    /// Seek like a caller that returned to the first block in between. It never
    /// finds an empty block installed, whose data are those of the next block.
    pub(in crate::htsjdk::samtools) fn seekAfresh(&mut self, position: i64) -> io::Result<()> {
        let current = self.state.get_mut().current.as_ref();
        let empty = current.is_some_and(|block| block.bytes.is_empty());
        self.seek_with_cache(position, !empty)
    }

    /// Seek and load the block again, also if it is the current one.
    pub(in crate::htsjdk::samtools) fn seekWithoutCache(
        &mut self,
        position: i64,
    ) -> io::Result<()> {
        self.seek_with_cache(position, false)
    }

    /// Convenience overload for an uncompressed byte offset in a .gzi index.
    pub fn seekWithIndex(&mut self, index: &GZIIndex, uncompressed_offset: i64) -> io::Result<()> {
        let virtual_offset = index
            .getVirtualOffsetForSeek(uncompressed_offset)
            .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
        self.seek(virtual_offset)
    }

    /// Panics where [Self::tryFilePointer] returns an error.
    pub fn getFilePointer(&self) -> i64 {
        self.tryFilePointer().unwrap_or_else(|e| panic!("{e}"))
    }

    /// The message of Java's IllegalArgumentException if the position has no
    /// virtual pointer, as in the part of a member behind its first 64 KiB.
    pub fn tryFilePointer(&self) -> Result<i64, String> {
        let state = self.state.borrow();
        let block = state.current.as_ref();
        block.map_or(Ok(0), |block| block.file_pointer(state.offset))
    }

    /// The position, or the exception itself.
    pub(in crate::htsjdk) fn filePointer(&self) -> io::Result<i64> {
        self.tryFilePointer().map_err(Self::position_error)
    }
    pub(super) fn position_error(message: String) -> io::Error {
        io::Error::new(
            ErrorKind::InvalidInput,
            SAMException::withClassName("java.lang.IllegalArgumentException", message),
        )
    }

    pub fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }

    pub const fn getFileBlock(bgzf_offset: i64) -> i64 {
        Pointer::getBlockAddress(bgzf_offset)
    }

    /// Inspect a marked stream's header and restore its cursor.
    pub fn isValidFile(stream: &mut (impl CramInput + ?Sized)) -> io::Result<bool> {
        if !stream.mark_supported() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Cannot test non-buffered stream",
            ));
        }
        stream.mark_input(C::BLOCK_HEADER_LENGTH as i32)?;
        let mut header = [0; C::BLOCK_HEADER_LENGTH];
        let mut count = 0;
        while count < header.len() {
            let remaining = header.len() - count;
            let n = stream.read_range(&mut header, count as i32, remaining as i32)?;
            if n <= 0 {
                break;
            }
            count += n as usize;
        }
        stream.reset_input()?;
        Ok(count == header.len()
            && header[0] == C::GZIP_ID1
            && header[1] == C::GZIP_ID2
            && header[3] & C::GZIP_FLG != 0
            && header[10] == C::GZIP_XLEN as u8
            && header[12] == C::BGZF_ID1
            && header[13] == C::BGZF_ID2)
    }

    /// Both File and Path overloads accept a local path.
    pub fn checkTermination(path: impl AsRef<Path>) -> io::Result<FileTermination> {
        let mut file = File::open(path)?;
        // A pipe or terminal has no size and cannot be positioned. HTSJDK sees
        // zero bytes and does not try to read it.
        let kind = file.metadata()?.file_type();
        if !kind.is_file() && !kind.is_dir() {
            return Ok(FileTermination::DEFECTIVE);
        }
        Self::checkTerminationChannel(&mut file)
    }

    /// Restore the input position after successful classification.
    pub fn checkTerminationChannel(
        channel: &mut (impl Read + Seek + ?Sized),
    ) -> io::Result<FileTermination> {
        let start = channel.stream_position()?;
        let status = classify_tail(channel)?;
        channel.seek(SeekFrom::Start(start))?;
        Ok(status)
    }

    /// Corresponds to the deprecated Java File overload.
    pub fn assertNonDefectiveFile(path: impl AsRef<Path>) -> io::Result<()> {
        Self::assertNonDefectivePath(path)
    }

    pub fn assertNonDefectivePath(path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        if Self::checkTermination(path)? == FileTermination::DEFECTIVE {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                SAMException::withMessage(format!(
                    "{} does not have a valid GZIP block at the end of the file.",
                    super::IOUtil::displayUri(path)
                )),
            ));
        }
        Ok(())
    }
}

fn classify_tail(channel: &mut (impl Read + Seek + ?Sized)) -> io::Result<FileTermination> {
    let size = channel.seek(SeekFrom::End(0))?;
    let mut last = [0; C::EMPTY_GZIP_BLOCK.len()];
    if size < last.len() as u64 {
        return Ok(FileTermination::DEFECTIVE);
    }
    channel.seek(SeekFrom::Start(size - last.len() as u64))?;
    channel.read_exact(&mut last)?;
    if last == C::EMPTY_GZIP_BLOCK {
        return Ok(FileTermination::HAS_TERMINATOR_BLOCK);
    }

    let length = size.min(C::MAX_COMPRESSED_BLOCK_SIZE as u64);
    channel.seek(SeekFrom::Start(size - length))?;
    let mut tail = vec![0; length as usize];
    channel.read_exact(&mut tail)?;
    // Match the first preamble encountered when scanning backwards. A size
    // mismatch at that preamble immediately classifies the tail as defective.
    for i in (0..=tail.len() - last.len()).rev() {
        if tail[i..].starts_with(&C::GZIP_BLOCK_PREAMBLE) {
            if block_length(&tail[i..]) == tail.len() - i {
                return Ok(FileTermination::HAS_HEALTHY_LAST_BLOCK);
            }
            break;
        }
    }
    Ok(FileTermination::DEFECTIVE)
}

impl LocationAware for BlockCompressedInputStream<'_> {
    fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }
    fn tryPosition(&self) -> io::Result<i64> {
        self.filePointer()
    }
}

impl CramInput for BlockCompressedInputStream<'_> {
    fn read_byte(&mut self) -> io::Result<i32> {
        self.read()
    }

    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        self.readBuffer(data)
    }

    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.readRange(data, offset, length)
    }

    fn available_bytes(&self) -> io::Result<i32> {
        self.available()
    }

    fn close_input(&mut self) -> io::Result<()> {
        self.close()
    }
}

/// Like HTSJDK's `read(byte[], int, int)`, fill `dst` across members and stop at the first empty
/// one. Rust's `Read` cannot return a count together with an error, and must not lose what it has
/// copied. So the error waits for the next request. In Java such a request fails as a whole, see
/// `readRange` and [`BlockCompressedInputStream::failingWhole`].
pub(super) fn read_members<S>(
    state: &mut S,
    dst: &mut [u8],
    mut load: impl FnMut(&mut S) -> io::Result<Option<(&[u8], &mut usize)>>,
    defer: impl FnOnce(&mut S, io::Error),
) -> io::Result<usize> {
    let mut copied = 0;
    while copied < dst.len() {
        let (block, offset) = match load(state) {
            Ok(Some(parts)) => parts,
            Ok(None) => break,
            Err(error) if copied > 0 => {
                defer(state, error);
                break;
            }
            Err(error) => return Err(error),
        };
        let bytes = &block[*offset..];
        if bytes.is_empty() {
            break;
        }
        let n = bytes.len().min(dst.len() - copied);
        dst[copied..copied + n].copy_from_slice(&bytes[..n]);
        *offset += n;
        copied += n;
    }
    Ok(copied)
}

/// Java InputStream.readAllBytes (stream_buffering.md, I9) asks for 8192 bytes at a time,
/// and for the rest after a short answer. An empty member ends the data if such a request starts
/// at it. The bytes are appended without that detour, and the end of the input ends all of this.
pub(super) fn read_all_members<S>(
    state: &mut S,
    dst: &mut Vec<u8>,
    mut load: impl FnMut(&mut S) -> io::Result<Option<(&[u8], &mut usize)>>,
) -> io::Result<usize> {
    let initial = dst.len();
    let mut partial = false;
    loop {
        let (block, offset) = match load(state) {
            Ok(Some(parts)) => parts,
            Ok(None) => break,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let bytes = &block[*offset..];
        if bytes.is_empty() {
            if !partial {
                break;
            }
            partial = false;
            continue;
        }
        dst.try_reserve(bytes.len())
            .map_err(|_| io::Error::from(ErrorKind::OutOfMemory))?;
        dst.extend_from_slice(bytes);
        *offset = block.len();
        partial = !(dst.len() - initial).is_multiple_of(8192);
    }
    Ok(dst.len() - initial)
}

/// 0 stands for the -1 of HTSJDK. The next read goes on behind an empty member. Only a read that
/// starts at one reports the end of the input.
impl Read for BlockCompressedInputStream<'_> {
    fn read_to_end(&mut self, dst: &mut Vec<u8>) -> io::Result<usize> {
        read_all_members(self.state.get_mut(), dst, State::decoded_member)
    }

    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if self.state.get_mut().whole {
            let length = i32::try_from(dst.len()).unwrap_or(i32::MAX);
            return Ok(self.readRange(dst, 0, length)?.max(0) as usize);
        }
        read_members(
            self.state.get_mut(),
            dst,
            State::decoded_member,
            |state, error| state.pending = Some(error),
        )
    }
}

/// Sequential text as Java's character readers see it through a BGZF stream.
///
/// They request 8 KiB at a time and go on until their buffer is full or
/// `available()` is zero. This decides what a caller gets:
/// - Lines in the buffer before a damaged member are lost if the same round of
///   requests runs into the damage.
/// - An empty member ends a round. It ends the input as well, for one attempt,
///   if a request starts at it.
/// - `available()` hides an IOException, but not other exceptions.
///
/// The end is not final. HTSJDK's readers behave like this after one:
/// - SAMTextHeaderCodec looks at one character with `peek()`. If the input starts
///   with an empty member, this is an end, and the header is empty. SAMTextReader
///   then calls `readLine()`, which asks again and gets the data behind the empty
///   member, or their error. So a header there becomes the first record.
/// - `readLine()` returns what it has at an end. The next call asks again. After
///   a call that has returned null SAMTextReader does not ask any more.
/// - BAMRecordCodec takes an end at the length of a record for the end of the
///   file. BAMFileReader does not ask again.
/// - GZIPInputStream stays at its end.
///
/// So nothing may be taken from the input at an end, neither data nor an error.
/// The search for lost data waits until the reader is dropped.
pub(in crate::htsjdk::samtools) struct TextReads<'a> {
    input: BlockCompressedInputStream<'a>,
    name: Option<String>,
    /// Since when requests meet an end.
    ended: Option<held_messages::Place>,
}
impl<'a> TextReads<'a> {
    pub(in crate::htsjdk::samtools) fn open(
        input: BlockCompressedInputStream<'a>,
        path: Option<&Path>,
    ) -> CharacterReads<Self> {
        let input = Self {
            input: input.forLines(),
            name: path
                .filter(|p| p.is_file())
                .map(|p| p.display().to_string()),
            ended: None,
        };
        CharacterReads::new(input, Defaults::NON_ZERO_BUFFER_SIZE as usize)
    }
}
impl Drop for TextReads<'_> {
    fn drop(&mut self) {
        if let Some(place) = self.ended.take() {
            place.print_with(|| self.input.warn_about_end(self.name.as_deref(), false, None));
        }
    }
}
impl Read for TextReads<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.input.readBuffer(bytes);
        if matches!(count, Ok(..=0)) {
            self.ended.get_or_insert_with(held_messages::place);
        } else {
            self.ended = None;
        }
        Ok(count?.max(0) as usize)
    }
}
impl Available for TextReads<'_> {
    fn available(&mut self) -> io::Result<usize> {
        self.input.available_to_text()
    }
}
#[cfg(test)]
mod tests {
    use super::super::BlockCompressedOutputStream;
    use super::*;
    use crate::htsjdk::samtools::seekablestream::ByteArraySeekableStream;
    use std::io::Write;

    fn size(member: u32) -> u32 {
        (member * 7919 + 1) % 60000
    }

    /// Members of many sizes and the addresses where they start.
    fn members() -> (Vec<u8>, Vec<usize>) {
        let (mut file, mut starts) = (Vec::new(), Vec::new());
        let mut stream = BlockCompressedOutputStream::new(&mut file, None).unwrap();
        for i in 0..60u32 {
            starts.push((stream.getFilePointer() >> 16) as usize);
            let bytes = (0..size(i)).map(|j| ((j * (i + 3)) >> 5) as u8);
            stream.write_all(&bytes.collect::<Vec<_>>()).unwrap();
            stream.flush().unwrap();
        }
        stream.close().unwrap();
        drop(stream);
        (file, starts)
    }

    /// The length and the checksum of what a read gave, or its error, and the
    /// position after it.
    type Step = (Result<(i32, u32), String>, i64);

    /// What a consumer sees that reads, seeks now and then, and asks again after
    /// each end and each error.
    fn trace(file: &[u8], ahead: bool) -> Vec<Step> {
        let mut stream =
            BlockCompressedInputStream::fromSeekable(ByteArraySeekableStream::new(file));
        let (mut seen, mut ends) = (Vec::new(), 0);
        let mut bytes = vec![0; 5000];
        while ends < 4 {
            if ahead {
                stream.start_inflate();
            }
            let result = stream.readBuffer(&mut bytes);
            ends += i32::from(!matches!(result, Ok(n) if n > 0));
            let result = result.map(|n| (n, crc32fast::hash(&bytes[..n.max(0) as usize])));
            seen.push((result.map_err(|e| e.to_string()), stream.getFilePointer()));
            if seen.len() % 50 == 49 {
                let result = stream.seek(seen[seen.len() - seen.len() % 3 - 1].1);
                let result = result.map(|()| (0, 0)).map_err(|e| e.to_string());
                seen.push((result, stream.getFilePointer()));
            }
        }
        seen
    }

    #[test]
    fn reading_ahead_changes_nothing() {
        let (file, starts) = members();
        let (start, end) = (starts[40], starts[41]);
        let mut files = vec![
            file.clone(),
            file[..start].to_vec(),
            file[..end - 9].to_vec(),
        ];
        // An empty member, bad data, and an ISIZE that is too large or too small.
        let mut empty = file.clone();
        empty.splice(start..start, C::EMPTY_GZIP_BLOCK);
        files.push(empty);
        for (at, change) in [
            ((start + end) / 2, 255),
            (end - 4, 1),
            (end - 3, 128),
            (start, 1),
        ] {
            let mut damaged = file.clone();
            damaged[at] ^= change;
            files.push(damaged);
        }
        for (i, file) in files.iter().enumerate() {
            let serial = trace(file, false);
            assert!(serial.len() > 100);
            assert!(serial == trace(file, true), "file {i}");
        }
    }
}

#[cfg(test)]
mod native_read_tests {
    use crate::htsjdk::samtools::util::{
        AsyncBlockCompressedInputStream, BlockCompressedInputStream, BlockCompressedOutputStream,
    };
    use std::io::{Cursor, Read};

    fn encode(data: &[u8], terminate: bool) -> Vec<u8> {
        let mut encoded = Vec::new();
        {
            let mut out = BlockCompressedOutputStream::new(&mut encoded, None).unwrap();
            out.write(data).unwrap();
            out.closeWithTerminator(terminate).unwrap();
        }
        encoded
    }

    fn readers(input: Vec<u8>) -> [Box<dyn Read>; 2] {
        [
            Box::new(BlockCompressedInputStream::new(Cursor::new(input.clone()))),
            Box::new(AsyncBlockCompressedInputStream::new(Cursor::new(input))),
        ]
    }

    #[test]
    fn partial_window_and_exact_boundary() {
        let mut input = encode(b"ab", false);
        input.extend(encode(b"c", true));
        input.extend(encode(b"de", true));
        for mut r in readers(input.clone()) {
            let mut dst = [0; 4];
            assert_eq!(r.read(&mut dst).unwrap(), 3);
            assert_eq!(&dst[..3], b"abc");
            assert_eq!(r.read(&mut dst).unwrap(), 2);
            assert_eq!(&dst[..2], b"de");
            assert_eq!(r.read(&mut dst).unwrap(), 0);
        }
        for mut r in readers(input) {
            let mut dst = [0; 3];
            assert_eq!(r.read(&mut dst).unwrap(), 3);
            assert_eq!(&dst, b"abc");
            assert_eq!(r.read(&mut dst).unwrap(), 0);
            assert_eq!(r.read(&mut dst).unwrap(), 2);
            assert_eq!(&dst[..2], b"de");
        }
    }

    #[test]
    fn report_failure_after_returning_prefix() {
        let mut input = encode(b"abc", false);
        input.extend_from_slice(&[0x1f, 0x8b, 8]);
        for mut r in readers(input) {
            let mut dst = [0; 16];
            assert_eq!(r.read(&mut dst).unwrap(), 3);
            assert_eq!(&dst[..3], b"abc");
            assert_eq!(r.read(&mut []).unwrap(), 0);
            assert!(r.read(&mut dst).is_err());
        }
    }
}
