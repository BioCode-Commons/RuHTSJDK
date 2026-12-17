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

/// A decompressed member or a deferred input error, corresponding to the
/// protected nested Java class used by the block reader.
#[derive(Debug)]
pub struct DecompressedBlock {
    address: i64,
    bytes: Vec<u8>,
    compressed_size: i32,
    exception: Option<io::Error>,
}

impl DecompressedBlock {
    pub fn new(address: i64, bytes: Vec<u8>, compressed_size: i32) -> Self {
        Self {
            address,
            bytes,
            compressed_size,
            exception: None,
        }
    }

    pub fn withException(address: i64, compressed_size: i32, exception: io::Error) -> Self {
        Self {
            address,
            bytes: Vec::new(),
            compressed_size,
            exception: Some(exception),
        }
    }

    fn next_address(&self) -> i64 {
        self.address + i64::from(self.compressed_size)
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

/// The async worker can read ahead even past physical EOF. Tag each
/// queued result so the foreground stops at that EOF without waiting for
/// another result. Only the decoder can identify a partial header.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockKind {
    Member,
    Empty,
    Eof,
    ShortHeader,
}

/// Return bytes from at most one data block. Empty members may separate
/// concatenated text files. A partial header is ignored only after one.
pub(super) fn text_available(
    mut previous: BlockKind,
    mut next: impl FnMut() -> (io::Result<usize>, BlockKind),
) -> io::Result<usize> {
    loop {
        match next() {
            (Ok(0), BlockKind::Empty) => previous = BlockKind::Empty,
            (Err(_), BlockKind::ShortHeader) if previous == BlockKind::Empty => return Ok(0),
            (result, _) => return result,
        }
    }
}

struct State<'a> {
    kind: BlockKind,
    source: Source<'a>,
    gunzipper: BlockGunzipper,
    compressed: Vec<u8>,
    stream_offset: i64,
    current: Option<DecompressedBlock>,
    offset: usize,
}

impl State<'_> {
    fn end_of_block(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|b| b.bytes.len() == self.offset)
    }

    fn available(&mut self) -> io::Result<usize> {
        if self.current.is_none() || self.end_of_block() {
            self.load_block(true)?;
        }
        Ok(self.remaining().len())
    }

    fn remaining(&self) -> &[u8] {
        self.current
            .as_ref()
            .map_or(&[], |b| &b.bytes[self.offset..])
    }

    fn load_block(&mut self, check_error: bool) -> io::Result<()> {
        let mut block = self.process_next_block()?;
        self.offset = 0;
        let error = block.exception.take();
        self.current = Some(block);
        if let (true, Some(error)) = (check_error, error) {
            return Err(error);
        }
        Ok(())
    }

    fn process_next_block(&mut self) -> io::Result<DecompressedBlock> {
        self.kind = BlockKind::Member;
        let address = self.stream_offset;
        self.compressed.resize(C::MAX_COMPRESSED_BLOCK_SIZE, 0);
        let header = match self
            .source
            .read_bytes(&mut self.compressed, 0, C::BLOCK_HEADER_LENGTH)
        {
            Ok(n) => n,
            Err(e) => return Ok(DecompressedBlock::withException(address, 0, e)),
        };
        self.stream_offset += header as i64;
        if header == 0 {
            self.kind = BlockKind::Eof;
            return Ok(DecompressedBlock::new(address, Vec::new(), 0));
        }
        if header != C::BLOCK_HEADER_LENGTH {
            self.kind = BlockKind::ShortHeader;
            return Ok(DecompressedBlock::withException(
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
            ));
        }
        let length = block_length(&self.compressed);
        if !(C::BLOCK_HEADER_LENGTH..=self.compressed.len()).contains(&length) {
            return Ok(DecompressedBlock::withException(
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
            ));
        }
        let body = match self
            .source
            .read_bytes(&mut self.compressed, header, length - header)
        {
            Ok(n) => n,
            Err(e) => return Ok(DecompressedBlock::withException(address, 0, e)),
        };
        self.stream_offset += body as i64;
        if body != length - header {
            return Ok(DecompressedBlock::withException(
                address,
                length as i32,
                io::Error::new(
                    ErrorKind::UnexpectedEof,
                    format!(
                        "{}{}",
                        BlockCompressedInputStream::PREMATURE_END_MSG,
                        self.source.name()
                    ),
                ),
            ));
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
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                crate::htsjdk::samtools::SAMFormatException::withMessage(
                    "Did not inflate expected amount",
                ),
            ));
        }
        let mut bytes = self.current.take().map(|b| b.bytes).unwrap_or_default();
        if bytes.len() != size as usize {
            bytes.clear();
            bytes.resize(size as usize, 0);
        }
        self.gunzipper
            .unzipBlock(&mut bytes, &self.compressed, length)?;
        if bytes.is_empty() {
            self.kind = BlockKind::Empty;
        }
        Ok(DecompressedBlock::new(address, bytes, length as i32))
    }

    fn eof(&self) -> io::Result<bool> {
        if let (Source::File(file), Some(block)) = (&self.source, &self.current) {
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
/// Native [`Read`] returns zero at an empty BGZF member by default.
/// For concatenated text, see [`Self::withTextReads`].
/// Use open, fromFile or fromSeekable to enable virtual seeks. A custom
/// SeekableStream may supply random access to a remote resource.
pub struct BlockCompressedInputStream<'a> {
    // CramInput::available_bytes takes a shared reference. Checking BGZF
    // availability can itself require a blocking read and decompression.
    state: RefCell<State<'a>>,
    text_reads: bool,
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
            text_reads: false,
            state: RefCell::new(State {
                kind: BlockKind::Eof,
                source,
                gunzipper: BlockGunzipper::withInflaterFactory(factory),
                compressed: Vec::new(),
                stream_offset: 0,
                current: None,
                offset: 0,
            }),
        }
    }

    /// Enable sequential text reading through [`Read`]. Use this when empty
    /// BGZF members can separate parts of one text stream, before wrapping
    /// the stream in a buffer or passing it to a generic reader.
    ///
    /// By default an empty member returns `Ok(0)`, which consumers such as
    /// [`Read::read_to_end`] treat as EOF. Text reads skip any number of
    /// empty members, even where a buffered HTSJDK reader can stop (for
    /// example, three in a row). A partial header of 1–17 bytes ends text
    /// only immediately after an empty member. Other errors propagate.
    ///
    /// Each read still returns data from at most one member. The Java-style
    /// methods keep their block boundaries in either mode. Leave the default
    /// in place for binary formats and indexed access.
    #[must_use]
    pub fn withTextReads(mut self) -> Self {
        self.text_reads = true;
        self
    }

    pub(super) fn blockKind(&self) -> BlockKind {
        self.state.borrow().kind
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
        self.state.get_mut().gunzipper.setCheckCrcs(check);
    }

    /// Number of unread bytes in the current block. If exhausted, load one block.
    pub fn available(&self) -> io::Result<i32> {
        Ok(self.state.borrow_mut().available()? as i32)
    }

    pub fn endOfBlock(&self) -> bool {
        self.state.borrow().end_of_block()
    }

    /// Consume a complete prefix of the current decoded block. A miss leaves
    /// the cursor untouched and never loads the next member. Commit before
    /// returning a view so a consumer error cannot rewind the stream.
    pub(in crate::htsjdk::samtools) fn takeBuffered<'b, T>(
        &'b mut self,
        select: impl FnOnce(&'b [u8]) -> Option<(usize, T)>,
    ) -> Option<T> {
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
        Some(value)
    }

    pub fn close(&mut self) -> io::Result<()> {
        let state = self.state.get_mut();
        state.kind = BlockKind::Eof;
        match &mut state.source {
            Source::File(file) => file.close()?,
            Source::Stream(stream) => stream.close_input()?,
            Source::Closed => {}
        }
        state.source = Source::Closed;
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
            if let Some(i) = bytes.iter().position(|&b| matches!(b, b'\r' | b'\n')) {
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
        let result = self.seek_inner(position);
        // A seek can load a member even when the requested offset is invalid.
        self.state.get_mut().kind = BlockKind::Eof;
        result
    }

    fn seek_inner(&mut self, position: i64) -> io::Result<()> {
        let state = self.state.get_mut();
        let file = match &mut state.source {
            Source::Closed => return Err(io::Error::other(Self::CANNOT_SEEK_CLOSED_STREAM_MSG)),
            Source::Stream(_) => return Err(io::Error::other(Self::CANNOT_SEEK_STREAM_MSG)),
            Source::File(file) => file,
        };
        let address = Pointer::getBlockAddress(position);
        let within = Pointer::getBlockOffset(position) as usize;
        let available = if let Some(block) = state.current.as_ref().filter(|b| b.address == address)
        {
            block.bytes.len()
        } else {
            file.seek(address)?;
            state.stream_offset = address;
            // Java's direct nextBlock call during seek bypasses the normal
            // deferred exception check before calling available().
            state.load_block(false)?;
            state.available()?
        };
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
        state.offset = within;
        Ok(())
    }

    /// Convenience overload for an uncompressed byte offset in a .gzi index.
    pub fn seekWithIndex(&mut self, index: &GZIIndex, uncompressed_offset: i64) -> io::Result<()> {
        self.state.get_mut().kind = BlockKind::Eof;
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
        let (address, within) = if state.offset > 0 && state.end_of_block() {
            (block.next_address(), 0)
        } else {
            (block.address, state.offset as i32)
        };
        Pointer::makeFilePointer(address, within).expect("BGZF address exceeds 48 bits")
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

impl Read for BlockCompressedInputStream<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        // Limit an individual native Read to one block. A failing next
        // block cannot erase the byte count of an already successful read.
        if dst.is_empty() {
            return Ok(0);
        }
        let state = self.state.get_mut();
        let available = if self.text_reads {
            text_available(state.kind, || {
                let n = state.available();
                (n, state.kind)
            })?
        } else {
            state.available()?
        };
        let n = available.min(dst.len());
        dst[..n].copy_from_slice(&state.remaining()[..n]);
        state.offset += n;
        Ok(n)
    }
}
