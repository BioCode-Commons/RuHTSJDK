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
#![allow(non_snake_case)]

use super::{
    buffered_line_reader::decode_utf8, gzi_index::file_uri, zip::InflaterFactory,
    BlockCompressedFilePointerUtil as Pointer, BlockCompressedStreamConstants as C, BlockGunzipper,
    GZIIndex, LocationAware, RuntimeIOException,
};
use crate::htsjdk::samtools::{
    cram::io::{CramInput, InputStreamUtils},
    seekablestream::{SeekableFileStream, SeekablePathStream, SeekableStream},
    FileTruncatedException,
};
use std::{
    cell::RefCell,
    fmt,
    fs::File,
    io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom},
    path::Path,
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

// Text queries validate the entire decompressed member once. A classified
// member still owns exactly the original allocation, including if a file
// is mixed, interrupted by a split UTF-8 sequence, or read as raw bytes.
enum MemberBytes {
    Raw(Vec<u8>),
    Ascii(String),
    Mixed(Vec<u8>),
}

impl MemberBytes {
    fn classify(&mut self) {
        let Self::Raw(bytes) = self else { return };
        *self = if bytes.is_ascii() {
            match String::from_utf8(std::mem::take(bytes)) {
                Ok(text) => Self::Ascii(text),
                Err(error) => Self::Mixed(error.into_bytes()),
            }
        } else {
            Self::Mixed(std::mem::take(bytes))
        };
    }

    fn into_bytes(self) -> Vec<u8> {
        match self {
            Self::Raw(bytes) | Self::Mixed(bytes) => bytes,
            Self::Ascii(text) => text.into_bytes(),
        }
    }
}

impl std::ops::Deref for MemberBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Raw(bytes) | Self::Mixed(bytes) => bytes,
            Self::Ascii(text) => text.as_bytes(),
        }
    }
}

impl fmt::Debug for MemberBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

/// A decompressed member or a deferred input error, corresponding to the
/// protected nested Java class used by the block reader.
#[derive(Debug)]
pub struct DecompressedBlock {
    address: i64,
    bytes: MemberBytes,
    compressed_size: i32,
    exception: Option<io::Error>,
}

impl DecompressedBlock {
    pub fn new(address: i64, bytes: Vec<u8>, compressed_size: i32) -> Self {
        Self {
            address,
            bytes: MemberBytes::Raw(bytes),
            compressed_size,
            exception: None,
        }
    }

    pub fn withException(address: i64, compressed_size: i32, exception: io::Error) -> Self {
        Self {
            address,
            bytes: MemberBytes::Raw(Vec::new()),
            compressed_size,
            exception: Some(exception),
        }
    }

    fn next_address(&self) -> i64 {
        self.address + i64::from(self.compressed_size)
    }

    fn file_pointer(&self, offset: usize) -> i64 {
        let (address, within) = if offset > 0 && offset == self.bytes.len() {
            (self.next_address(), 0)
        } else {
            (self.address, offset as i32)
        };
        Pointer::makeFilePointer(address, within).expect("BGZF address exceeds 48 bits")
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

// The file cursor belongs exclusively to the reader. Workers only see
// bounded, owned members and never invoke a caller's rejection callback.
enum WireBlock {
    Ready(DecompressedBlock),
    Member(i64, usize, usize),
}

#[derive(Default)]
struct InflateJob {
    address: i64,
    length: usize,
    wire: Vec<u8>,
    bytes: Vec<u8>,
    exact: bool,
}

struct InflateLane {
    submit: std::sync::mpsc::Sender<InflateJob>,
    result: std::sync::mpsc::Receiver<InflateJob>,
    worker: std::thread::JoinHandle<()>,
}

#[derive(Default)]
struct InflateQueue {
    lanes: Vec<InflateLane>,
    spare: Vec<InflateJob>,
    first: usize,
    pending: usize,
    deferred: Option<io::Result<WireBlock>>,
}

impl Drop for InflateQueue {
    fn drop(&mut self) {
        for InflateLane {
            submit,
            result,
            worker,
        } in self.lanes.drain(..)
        {
            drop(submit);
            drop(result);
            let _ = worker.join();
        }
    }
}

impl InflateQueue {
    fn new(count: usize) -> Option<Box<Self>> {
        let mut q = Box::<Self>::default();
        for i in 0..count {
            let (submit, input) = std::sync::mpsc::channel::<InflateJob>();
            let (send, result) = std::sync::mpsc::channel();
            let worker = std::thread::Builder::new()
                .name(format!("bgzf-inflate-{i}"))
                .spawn(move || {
                    #[cfg(feature = "libdeflate")]
                    let mut decoder = super::zip::LibdeflateInflater::new(true);
                    while let Ok(mut job) = input.recv() {
                        job.exact = false;
                        #[cfg(feature = "libdeflate")]
                        {
                            let deflate = &job.wire
                                [C::BLOCK_HEADER_LENGTH..job.length - C::BLOCK_FOOTER_LENGTH];
                            job.exact = matches!(
                                decoder.nativeBlock(deflate, &mut job.bytes),
                                Some(Ok(n)) if n == job.bytes.len()
                            );
                        }
                        if send.send(job).is_err() {
                            break;
                        }
                    }
                })
                .ok()?;
            q.lanes.push(InflateLane {
                submit,
                result,
                worker,
            });
        }
        Some(q)
    }
}

struct State<'a> {
    source: Source<'a>,
    gunzipper: BlockGunzipper,
    allow_inflate: bool,
    inflate: Option<Box<InflateQueue>>,
    compressed: Vec<u8>,
    stream_offset: i64,
    current: Option<DecompressedBlock>,
    pending_read_error: Option<io::Error>,
    offset: usize,
}

impl State<'_> {
    fn end_of_block(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|b| b.bytes.len() == self.offset)
    }

    fn available(&mut self) -> io::Result<usize> {
        if let Some(error) = self.pending_read_error.take() {
            return Err(error);
        }
        if self.current.is_none() || self.end_of_block() {
            self.load_block(true)?;
        }
        Ok(self.remaining().len())
    }

    fn decoded_member(&mut self) -> io::Result<Option<(&[u8], &mut usize)>> {
        self.available()?;
        let Some(block) = self.current.as_ref() else {
            return Ok(None);
        };
        if block.compressed_size == 0 {
            return Ok(None);
        }
        Ok(Some((&block.bytes[..], &mut self.offset)))
    }

    fn remaining(&self) -> &[u8] {
        self.current
            .as_ref()
            .map_or(&[], |b| &b.bytes[self.offset..])
    }

    fn advance(&mut self) -> io::Result<Option<io::Error>> {
        let mut block = self.process_next_block()?;
        self.offset = 0;
        let error = block.exception.take();
        self.current = Some(block);
        Ok(error)
    }

    fn load_block(&mut self, check_error: bool) -> io::Result<()> {
        if let (true, Some(error)) = (check_error, self.advance()?) {
            return Err(error);
        }
        Ok(())
    }

    // StreamDecoder.inReady calls available between byte reads. Java
    // treats a checked IOException here as not ready. A truncated body
    // or failed inflation is a runtime error and must still propagate.
    fn text_ready(&mut self) -> io::Result<bool> {
        if let Some(error) = self.pending_read_error.take() {
            return Err(error);
        }
        if self.current.is_none() || self.end_of_block() {
            if let Some(error) = self.advance()? {
                if error
                    .get_ref()
                    .is_some_and(|e| e.is::<FileTruncatedException>())
                {
                    return Err(error);
                }
                return Ok(false);
            }
        }
        Ok(!self.remaining().is_empty())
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
                io::Error::new(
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
                io::Error::new(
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
        // Valid BGZF blocks decode to at most 64 KiB. HTSJDK also attempts
        // larger nonstandard members. A DEFLATE length/distance pair costs
        // at least two bits and yields at most 258 bytes. Avoid allocating
        // an impossible ISIZE from a damaged footer.
        if size as usize > length * 1032 {
            // A non-BGZF file can have an arbitrary apparent ISIZE. Preserve
            // the gunzipper's first diagnostic without allocating that size.
            BlockGunzipper::validate_header(&self.compressed[..length])?;
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                crate::htsjdk::samtools::SAMFormatException::withMessage(
                    "Did not inflate expected amount",
                ),
            ));
        }
        Ok(WireBlock::Member(address, length, size as usize))
    }

    fn inflate_serial(
        current: &mut Option<DecompressedBlock>,
        gunzipper: &mut BlockGunzipper,
        wire: &[u8],
        address: i64,
        length: usize,
        size: usize,
    ) -> io::Result<DecompressedBlock> {
        let previous = current.take().map(|b| b.bytes.into_bytes()).unwrap_or_default();
        let bytes = gunzipper.unzip_owned(previous, &wire[..length], size)?;
        Ok(DecompressedBlock::new(address, bytes, length as i32))
    }

    fn finish_read(&mut self, member: WireBlock) -> io::Result<DecompressedBlock> {
        match member {
            WireBlock::Ready(block) => Ok(block),
            WireBlock::Member(address, length, size) => Self::inflate_serial(
                &mut self.current,
                &mut self.gunzipper,
                &self.compressed,
                address,
                length,
                size,
            ),
        }
    }

    fn process_next_block(&mut self) -> io::Result<DecompressedBlock> {
        let Some(mut queue) = self.inflate.take() else {
            let member = self.read_member()?;
            return self.finish_read(member);
        };
        let result = self.inflate_ahead(&mut queue);
        self.inflate = Some(queue);
        result
    }

    fn inflate_ahead(&mut self, q: &mut InflateQueue) -> io::Result<DecompressedBlock> {
        // At most two members per lane. Stop scheduling at physical EOF,
        // an empty member, a read error, or any non-standard framing.
        while q.pending < q.lanes.len() * 2 && q.deferred.is_none() {
            let member = self.read_member();
            let (address, length, size) = match member {
                Ok(WireBlock::Member(a, n, sz))
                    if self.allow_inflate
                        && (1..=65536).contains(&sz)
                        && n > C::BLOCK_HEADER_LENGTH + C::BLOCK_FOOTER_LENGTH
                        && self.compressed[..4] == C::GZIP_BLOCK_PREAMBLE[..4]
                        && self.compressed[10..12] == C::GZIP_XLEN.to_le_bytes() =>
                {
                    (a, n, sz)
                }
                other => {
                    q.deferred = Some(other);
                    break;
                }
            };
            let mut job = q.spare.pop().unwrap_or_default();
            std::mem::swap(&mut job.wire, &mut self.compressed);
            job.address = address;
            job.length = length;
            job.bytes.resize(size, 0);
            let lane = (q.first + q.pending) % q.lanes.len();
            if let Err(failed) = q.lanes[lane].submit.send(job) {
                self.compressed = failed.0.wire;
                self.allow_inflate = false;
                q.deferred = Some(Ok(WireBlock::Member(address, length, size)));
                break;
            }
            q.pending += 1;
        }
        if q.pending == 0 {
            return self.finish_read(q.deferred.take().expect("empty read queue")?);
        }
        let mut job = q.lanes[q.first]
            .result
            .recv()
            .map_err(|_| io::Error::other("BGZF worker disconnected"))?;
        q.first = (q.first + 1) % q.lanes.len();
        q.pending -= 1;
        // Fall back in order for bad DEFLATE or ISIZE. The serial path
        // retains the preceding destination tail on an overstated ISIZE,
        // checks CRCs and performs any rejection callback exactly once.
        // Verify in stream order using the checksum policy in force when
        // this member is consumed. Replay a failure through the original
        // decoder to preserve its error and destination buffer semantics.
        let result = if job.exact
            && self.allow_inflate
            && (!self.gunzipper.checks_crc()
                || self
                    .gunzipper
                    .verify_crc(
                        &job.bytes,
                        u32::from_le_bytes(
                            job.wire[job.length - 8..job.length - 4].try_into().unwrap(),
                        ),
                    )
                    .is_ok())
        {
            let old = self.current.take().map(|b| b.bytes.into_bytes()).unwrap_or_default();
            let bytes = std::mem::replace(&mut job.bytes, old);
            Ok(DecompressedBlock::new(
                job.address,
                bytes,
                job.length as i32,
            ))
        } else {
            Self::inflate_serial(
                &mut self.current,
                &mut self.gunzipper,
                &job.wire,
                job.address,
                job.length,
                job.bytes.len(),
            )
        };
        q.spare.push(job);
        result
    }

    fn eof(&self) -> io::Result<bool> {
        if let (Source::File(file), Some(block)) = (&self.source, &self.current) {
            if self.inflate.is_some() {
                let remaining = file.length()? - block.next_address();
                return Ok(remaining == 0 || remaining == C::EMPTY_GZIP_BLOCK.len() as i64);
            }
            return Ok(file.eof()?
                || file.length()? - block.next_address() == C::EMPTY_GZIP_BLOCK.len() as i64);
        }
        Ok(false)
    }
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
                inflate: None,
                compressed: Vec::new(),
                stream_offset: 0,
                current: None,
                pending_read_error: None,
                offset: 0,
            }),
        }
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
    }

    /// Private opt-in for a disposable sequential local BGZF iterator.
    pub(crate) fn start_inflate(&mut self, count: usize) -> bool {
        if self.state.get_mut().gunzipper.checks_crc() {
            return false;
        }
        self.start_ordered_inflate(count)
    }

    // A single forward scan can opt into read-ahead with CRCs enabled.
    // Indexed seeks and other readers keep their existing serial fallback.
    pub(in crate::htsjdk::samtools) fn start_ordered_inflate(&mut self, count: usize) -> bool {
        let state = self.state.get_mut();
        if count == 0 || !state.allow_inflate || !matches!(state.source, Source::File(_)) {
            return false;
        }
        if state.inflate.is_none() {
            state.inflate = InflateQueue::new(count);
        }
        state.inflate.is_some()
    }

    /// Reproduce the JDK 17 InputStreamReader read boundaries for text.
    /// A short bulk read can end at an empty BGZF member. The readiness
    /// probe may consume the next member, then a later read can resume.
    /// Never loop looking for data after a zero-byte bulk read.
    pub(in crate::htsjdk::samtools) fn into_text_reader(self) -> impl Read + 'a {
        BgzfText {
            stream: self,
            ready_fn: |r| r.state.get_mut().text_ready(),
            read_fn: |r, bytes| r.readBuffer(bytes),
            char_limit: crate::htsjdk::samtools::Defaults::NON_ZERO_BUFFER_SIZE as usize,
            bytes: Vec::new(),
            ready: 0,
        }
    }

    /// Number of unread bytes in the current block. If exhausted, load one block.
    pub fn available(&self) -> io::Result<i32> {
        Ok(self.state.borrow_mut().available()? as i32)
    }

    pub(super) fn empty_member_end(&self) -> Option<i64> {
        self.state
            .borrow()
            .current
            .as_ref()
            .filter(|b| b.bytes.is_empty() && b.compressed_size > 0)
            .map(DecompressedBlock::next_address)
    }

    pub fn endOfBlock(&self) -> bool {
        self.state.borrow().end_of_block()
    }

    // Only call immediately before reading the next BAM length prefix. At
    // an exact block boundary, readRange would first load this same member.
    // Return false for its empty read (-1). A second read in that case could
    // silently cross an internal empty member. No record bytes are consumed.
    #[inline]
    pub(in crate::htsjdk::samtools) fn prepare_bam_record(
        &mut self,
        eligible: impl FnOnce() -> bool,
    ) -> bool {
        let state = self.state.get_mut();
        if !state.end_of_block()
            || state.pending_read_error.is_some()
            || state.inflate.is_some()
            || !eligible()
        {
            return true;
        }
        match state.available() {
            Ok(available) => available != 0,
            Err(error) => {
                // The exhausted buffer cannot yield a frame. Give the next
                // readRange the original error without retrying the source,
                // so BinaryCodec applies its own filename and exception rules.
                state.pending_read_error = Some(error);
                true
            }
        }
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

    // Consume an ASCII line from a single BGZF member. If the current line is
    // split, lacks LF or contains a non-ASCII byte, leave the position intact.
    pub(in crate::htsjdk) fn takeAsciiLineWithPointer(&mut self) -> Option<(&str, i64)> {
        let state = self.state.get_mut();
        let block = state.current.as_mut()?;
        if block.bytes.len() > 1 << 16 {
            return None;
        }
        block.bytes.classify();
        let at = state.offset;
        let remaining = block.bytes.get(at..)?;
        let end = memchr::memchr(b'\n', remaining)?;
        let prefix = match &block.bytes {
            MemberBytes::Ascii(text) => text.get(at..at + end)?,
            _ => {
                let prefix = &remaining[..end];
                if !prefix.is_ascii() {
                    return None;
                }
                std::str::from_utf8(prefix).ok()?
            }
        };
        state.offset = at + end + 1;
        Some((prefix, block.file_pointer(state.offset)))
    }

    /// Return the post-read virtual position while a view of the consumed
    /// bytes is still borrowed. Tabix can then filter before copying a line.
    pub(in crate::htsjdk) fn takeBufferedWithPointer<'b, T>(
        &'b mut self,
        select: impl FnOnce(&'b [u8]) -> Option<(usize, T)>,
    ) -> Option<(T, i64)> {
        let (value, block, offset) = self.take_buffered_prefix(select)?;
        Some((value, block.file_pointer(offset)))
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
        state.inflate = None;
        state.source = Source::Closed;
        state.pending_read_error = None;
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

    /// Load the member for a cross-block seek without consuming a second
    /// member or validating the offset. Both readers call available() exactly
    /// once after this step, then validate against the foreground block.
    pub(super) fn load_seek_member(&mut self, address: i64) -> io::Result<()> {
        let state = self.state.get_mut();
        match &mut state.source {
            Source::Closed => return Err(io::Error::other(Self::CANNOT_SEEK_CLOSED_STREAM_MSG)),
            Source::Stream(_) => return Err(io::Error::other(Self::CANNOT_SEEK_STREAM_MSG)),
            Source::File(file) => file.seek(address)?,
        }
        state.pending_read_error = None;
        state.inflate = None;
        state.stream_offset = address;
        // Java's direct nextBlock call during seek bypasses the normal
        // deferred exception check before calling available().
        state.load_block(false)
    }

    /// Seek by a compressed block address in bits 16..63 and an offset in bits 0..15.
    pub fn seek(&mut self, position: i64) -> io::Result<()> {
        let address = Pointer::getBlockAddress(position);
        let within = Pointer::getBlockOffset(position) as usize;
        let state = self.state.get_mut();
        let cached = state
            .current
            .as_ref()
            .filter(|b| matches!(state.source, Source::File(_)) && b.address == address);
        let available = if let Some(block) = cached {
            block.bytes.len()
        } else {
            self.load_seek_member(address)?;
            self.state.get_mut().available()?
        };
        let state = self.state.get_mut();
        if within > available || (within == available && !state.eof()?) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "{}{position} for {}",
                    Self::INVALID_FILE_PTR_MSG,
                    state.source.name()
                ),
            ));
        }
        state.pending_read_error = None;
        state.offset = within;
        Ok(())
    }

    /// Convenience overload for an uncompressed byte offset in a .gzi index.
    pub fn seekWithIndex(&mut self, index: &GZIIndex, uncompressed_offset: i64) -> io::Result<()> {
        let virtual_offset = index
            .getVirtualOffsetForSeek(uncompressed_offset)
            .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
        self.seek(virtual_offset)
    }

    pub fn getFilePointer(&self) -> i64 {
        let state = self.state.borrow();
        let Some(block) = &state.current else {
            return 0;
        };
        block.file_pointer(state.offset)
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
        Self::checkTerminationChannel(&mut File::open(path)?)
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
                format!(
                    "{} does not have a valid GZIP block at the end of the file.",
                    file_uri(path)?
                ),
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

// Like Java read(byte[], off, len), stop at the first empty member and
// return any prefix copied in this call. Rust Read cannot report both a
// byte count and an error, so surface a later failure on the next read.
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

// JDK 17 readAllBytes fills 8192-byte windows. An empty BGZF member
// following a partial window makes readRange return a short positive count,
// so the JDK retries. At the start of a read, it instead returns -1.
// Append directly from decoded blocks and never retry a physical EOF.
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

impl Read for BlockCompressedInputStream<'_> {
    fn read_to_end(&mut self, dst: &mut Vec<u8>) -> io::Result<usize> {
        read_all_members(self.state.get_mut(), dst, State::decoded_member)
    }

    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        read_members(
            self.state.get_mut(),
            dst,
            State::decoded_member,
            |state, error| {
                state.pending_read_error = Some(error);
            },
        )
    }
}

// The private adapter leaves binary reads unchanged. R is the original
// reader type so FastqReader can retain its existing API and close handling.
pub(in crate::htsjdk::samtools) struct BgzfText<R> {
    stream: R,
    ready_fn: fn(&mut R) -> io::Result<bool>,
    read_fn: fn(&mut R, &mut [u8]) -> io::Result<i32>,
    char_limit: usize,
    // UTF-8 occupies up to three bytes per UTF-16 code unit. Keep
    // both decoded excess bytes and the next decoder input here.
    bytes: Vec<u8>,
    ready: usize,
}
impl<'a> BgzfText<BufReader<BlockCompressedInputStream<'a>>> {
    pub(in crate::htsjdk::samtools) fn fastq(stream: BlockCompressedInputStream<'a>) -> Self {
        Self {
            // The outer BufReader owns the actual FASTQ line buffer.
            stream: BufReader::with_capacity(0, stream),
            ready_fn: |r| r.get_mut().state.get_mut().text_ready(),
            read_fn: |r, bytes| r.get_mut().readBuffer(bytes),
            char_limit: 8192,
            bytes: Vec::new(),
            ready: 0,
        }
    }
}

impl<R> BgzfText<R> {
    pub(in crate::htsjdk::samtools) fn into_inner(self) -> R {
        self.stream
    }

    // Return raw bytes, UTF-16 units and whether another character
    // would overflow the JDK reader's character buffer.
    fn prefix(data: &[u8], room: usize) -> (usize, usize, bool) {
        if data.is_ascii() {
            let n = data.len().min(room);
            return (n, n, n < data.len());
        }
        let (mut n, mut units) = (0, 0);
        for chunk in data.utf8_chunks() {
            for c in chunk.valid().chars() {
                if units + c.len_utf16() > room {
                    return (n, units, true);
                }
                n += c.len_utf8();
                units += c.len_utf16();
            }
            let bad = chunk.invalid();
            if !bad.is_empty() {
                // Leave an incomplete UTF-8 sequence for the next read.
                if std::str::from_utf8(&data[n..]).is_err_and(|e| e.error_len().is_none()) {
                    break;
                }
                if units == room {
                    return (n, units, true);
                }
                n += bad.len();
                units += 1;
            }
        }
        (n, units, false)
    }
}
impl<R> Read for BgzfText<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() || self.ready != 0 {
            let n = output.len().min(self.ready);
            output[..n].copy_from_slice(&self.bytes[..n]);
            self.bytes.drain(..n);
            self.ready -= n;
            return Ok(n);
        }
        let mut block = [0; 8192];
        let mut len = self.bytes.len();
        block[..len].copy_from_slice(&self.bytes);
        self.bytes.clear();
        let (mut written, mut chars) = (0, 0);
        let mut eof = false;
        loop {
            let (n, units, full) = if eof {
                (len, 0, true)
            } else {
                Self::prefix(&block[..len], self.char_limit - chars)
            };
            chars += units;
            // Copy only bytes that spill past the output buffer
            // into the small carry buffer. ASCII needs no allocation.
            let copy = n.min(output.len() - written);
            output[written..written + copy].copy_from_slice(&block[..copy]);
            written += copy;
            self.bytes.extend_from_slice(&block[copy..n]);
            if full
                || chars == self.char_limit
                || (chars != 0 && !(self.ready_fn)(&mut self.stream)?)
            {
                self.ready = self.bytes.len();
                self.bytes.extend_from_slice(&block[n..len]);
                return Ok(written);
            }
            block.copy_within(n..len, 0);
            len -= n;
            let count = (self.read_fn)(&mut self.stream, &mut block[len..])?;
            if count <= 0 {
                eof = true;
            } else {
                len += count as usize;
            }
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
