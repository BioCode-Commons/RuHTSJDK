/*
 * The MIT License
 *
 * Copyright (c) 2016 Daniel Cameron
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

//! BGZF decompression with bounded, ordered read-ahead.
//!
//! The native worker owns its source and starts on the first read or seek.
//! Sources must be Send + 'static. Use a seekable adapter for custom storage.
//! The caller observes only the current member, never the worker's speculative
//! file position. A seek to another member invalidates queued results.
#![allow(non_snake_case)]

use super::{
    block_compressed_input_stream::{text_available, BlockKind},
    buffered_line_reader::decode_utf8,
    zip::InflaterFactory,
    BlockCompressedFilePointerUtil as Pointer, BlockCompressedInputStream as Bgzf,
    BlockCompressedStreamConstants as Constants, BlockGunzipper, FileTermination, GZIIndex,
    LocationAware,
};
use crate::htsjdk::samtools::{
    cram::io::CramInput,
    seekablestream::{SeekableFileStream, SeekablePathStream, SeekableStream},
    DefaultSettings, Defaults, FileTruncatedException,
};
use std::{
    cell::RefCell,
    io::{self, BufReader, ErrorKind, Read, Seek},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread::{self, JoinHandle},
};

type Open = Box<dyn FnOnce() -> Bgzf<'static> + Send>;
const DEPTH: usize =
    (Defaults::NON_ZERO_BUFFER_SIZE as usize).div_ceil(Constants::MAX_COMPRESSED_BLOCK_SIZE);
struct FileInfo {
    name: String,
    length: Option<i64>,
}
struct Block {
    kind: BlockKind,
    start: i64,
    next: i64,
    data: Vec<u8>,
    exception: Option<io::Error>,
}
impl Block {
    /// Read exactly one member through the synchronous decoder. Consuming
    /// its last byte advances the decoder to the next virtual block address.
    fn read_from(input: &mut Bgzf<'_>, mut data: Vec<u8>) -> Self {
        let mut start = input.getFilePointer();
        let result = (|| -> io::Result<()> {
            let size = input.available()? as usize;
            start = input.getFilePointer();
            data.resize(size, 0);
            if size != 0 {
                Read::read_exact(input, &mut data)?;
            }
            Ok(())
        })();
        let exception = result.err().map(|e| {
            data.clear();
            if e.kind() == ErrorKind::UnexpectedEof
                && e.to_string().starts_with(Bgzf::PREMATURE_END_MSG)
            {
                io::Error::new(
                    ErrorKind::UnexpectedEof,
                    FileTruncatedException::withMessage(e.to_string()),
                )
            } else {
                e
            }
        });
        Self {
            start,
            next: input.getFilePointer(),
            kind: input.blockKind(),
            data,
            exception,
        }
    }
}

enum Request {
    Read(usize, Vec<u8>),
    Seek(i64, Sender<io::Result<()>>),
}
fn disconnected() -> io::Error {
    io::Error::new(ErrorKind::BrokenPipe, "BGZF decompression worker stopped")
}

struct Worker {
    send: Sender<Request>,
    receive: Receiver<Block>,
    thread: JoinHandle<io::Result<()>>,
    generation: Arc<AtomicUsize>,
    outstanding: usize,
    depth: usize,
}
impl Worker {
    fn new(open: Open, depth: usize, check: Arc<AtomicBool>) -> io::Result<Self> {
        let (send, requests) = mpsc::channel();
        let (results, receive) = mpsc::channel();
        let generation = Arc::new(AtomicUsize::new(0));
        let active = generation.clone();
        let thread = thread::Builder::new()
            .name("BGZF read-ahead".to_owned())
            .spawn(move || {
                let mut input = open();
                while let Ok(request) = requests.recv() {
                    input.setCheckCrcs(check.load(Ordering::Acquire));
                    match request {
                        Request::Read(epoch, buffer) => {
                            if epoch != active.load(Ordering::Acquire) {
                                continue;
                            }
                            let block = Block::read_from(&mut input, buffer);
                            if epoch == active.load(Ordering::Acquire)
                                && results.send(block).is_err()
                            {
                                break;
                            }
                        }
                        Request::Seek(position, ack) => {
                            let _ = ack.send(input.seek(position));
                        }
                    }
                }
                input.close()
            })?;
        Ok(Self {
            send,
            receive,
            thread,
            generation,
            outstanding: 0,
            depth,
        })
    }
    /// Credit is returned only on foreground consumption. The count includes
    /// pending requests, the active decompression and all queued results.
    fn schedule(&mut self, mut reuse: Vec<u8>) -> io::Result<()> {
        let epoch = self.generation.load(Ordering::Relaxed);
        while self.outstanding < self.depth {
            self.send
                .send(Request::Read(epoch, std::mem::take(&mut reuse)))
                .map_err(|_| disconnected())?;
            self.outstanding += 1;
        }
        Ok(())
    }
    fn next(&mut self, reuse: Vec<u8>) -> io::Result<Block> {
        self.schedule(Vec::new())?;
        let block = self.receive.recv().map_err(|_| disconnected())?;
        self.outstanding -= 1;
        self.schedule(reuse)?;
        Ok(block)
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.generation.fetch_add(1, Ordering::AcqRel);
        let (send, receive) = mpsc::channel();
        self.send
            .send(Request::Seek(position, send))
            .map_err(|_| disconnected())?;
        let status = receive.recv().map_err(|_| disconnected())?;
        // Acknowledgement follows all older commands, including a read
        // already in progress when the generation changed.
        self.receive.try_iter().for_each(drop);
        self.outstanding = 0;
        status
    }
    fn close(self) -> io::Result<()> {
        self.generation.fetch_add(1, Ordering::AcqRel);
        drop(self.send);
        self.thread.join().map_err(|_| disconnected())?
    }
}

struct State {
    open: Option<Open>,
    worker: Option<Worker>,
    check: Arc<AtomicBool>,
    depth: usize,
    file: Option<FileInfo>,
    current: Option<Block>,
    offset: usize,
    closed: bool,
}
impl State {
    fn worker(&mut self) -> io::Result<&mut Worker> {
        if self.worker.is_none() {
            let open = self.open.take().ok_or_else(disconnected)?;
            self.worker = Some(Worker::new(open, self.depth, self.check.clone())?);
        }
        self.worker.as_mut().ok_or_else(disconnected)
    }
    fn close(&mut self) -> io::Result<()> {
        self.closed = true;
        self.current = None;
        self.offset = 0;
        if let Some(worker) = self.worker.take() {
            return worker.close();
        }
        if let Some(open) = self.open.take() {
            return open().close();
        }
        Ok(())
    }
    fn end(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|b| b.data.len() == self.offset)
    }
    fn forget_kind(&mut self) {
        if let Some(block) = &mut self.current {
            block.kind = BlockKind::Eof;
        }
    }
    fn block_kind(&self) -> BlockKind {
        self.current.as_ref().map_or(BlockKind::Eof, |b| b.kind)
    }
    fn remaining(&self) -> &[u8] {
        self.current
            .as_ref()
            .map_or(&[], |b| &b.data[self.offset..])
    }
    fn available(&mut self) -> io::Result<usize> {
        if self.closed {
            return Ok(0);
        }
        if self.current.is_none() || self.end() {
            let reuse = self.current.take().map_or_else(Vec::new, |b| b.data);
            self.offset = 0;
            let mut block = self.worker()?.next(reuse)?;
            let error = block.exception.take();
            self.current = Some(block);
            if let Some(e) = error {
                return Err(e);
            }
        }
        Ok(self.remaining().len())
    }
    fn pointer(&self) -> i64 {
        let Some(block) = self.current.as_ref() else {
            return 0;
        };
        if self.offset > 0 && self.end() {
            block.next
        } else {
            block.start | self.offset as i64
        }
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        if self.closed {
            return Err(io::Error::other(Bgzf::CANNOT_SEEK_CLOSED_STREAM_MSG));
        }
        if self.file.is_none() {
            return Err(io::Error::other(Bgzf::CANNOT_SEEK_STREAM_MSG));
        }
        let start = position & !65535;
        let offset = Pointer::getBlockOffset(position) as usize;
        if self.current.as_ref().is_none_or(|b| b.start != start) {
            self.worker()?.seek(start)?;
            self.current = None;
            self.offset = 0;
            self.available()?;
        }
        let block = self.current.as_ref().ok_or_else(disconnected)?;
        let file = self.file.as_ref().ok_or_else(disconnected)?;
        let next = Pointer::getBlockAddress(block.next);
        let eof = block.data.is_empty()
            || file.length.is_some_and(|length| {
                length == next || length - next == Constants::EMPTY_GZIP_BLOCK.len() as i64
            });
        if offset > block.data.len() || (offset == block.data.len() && !eof) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("{}{position} for {}", Bgzf::INVALID_FILE_PTR_MSG, file.name),
            ));
        }
        self.offset = offset;
        Ok(())
    }
}

/// Native [`Read`] returns zero at an empty BGZF member by default.
/// For concatenated text, see [`Self::withTextReads`].
pub struct AsyncBlockCompressedInputStream {
    state: RefCell<State>,
    text_reads: bool,
}
impl AsyncBlockCompressedInputStream {
    pub const INCORRECT_HEADER_SIZE_MSG: &'static str = Bgzf::INCORRECT_HEADER_SIZE_MSG;
    pub const UNEXPECTED_BLOCK_LENGTH_MSG: &'static str = Bgzf::UNEXPECTED_BLOCK_LENGTH_MSG;
    pub const PREMATURE_END_MSG: &'static str = Bgzf::PREMATURE_END_MSG;
    pub const CANNOT_SEEK_STREAM_MSG: &'static str = Bgzf::CANNOT_SEEK_STREAM_MSG;
    pub const CANNOT_SEEK_CLOSED_STREAM_MSG: &'static str = Bgzf::CANNOT_SEEK_CLOSED_STREAM_MSG;
    pub const INVALID_FILE_PTR_MSG: &'static str = Bgzf::INVALID_FILE_PTR_MSG;

    fn lazy(open: Open, file: Option<FileInfo>, depth: usize) -> Self {
        Self {
            text_reads: false,
            state: RefCell::new(State {
                open: Some(open),
                worker: None,
                check: Arc::new(AtomicBool::new(false)),
                depth,
                file,
                current: None,
                offset: 0,
                closed: false,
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

    pub fn new(input: impl Read + Send + 'static) -> Self {
        Self::withInflaterFactory(input, BlockGunzipper::getDefaultInflaterFactory())
    }
    pub fn withInflaterFactory(
        input: impl Read + Send + 'static,
        factory: InflaterFactory,
    ) -> Self {
        Self::lazy(
            Box::new(move || Bgzf::withInflaterFactory(input, factory)),
            None,
            DEPTH,
        )
    }
    pub fn fromCramInput(input: impl CramInput + Send + 'static) -> Self {
        Self::lazy(Box::new(move || Bgzf::fromCramInput(input)), None, DEPTH)
    }
    /// Apply an explicit settings snapshot. Zero disables input buffering
    /// while retaining the default number of read-ahead slots.
    pub fn withSettings(
        input: impl Read + Send + 'static,
        factory: InflaterFactory,
        settings: &DefaultSettings,
    ) -> io::Result<Self> {
        let depth = usize::try_from(settings.NON_ZERO_BUFFER_SIZE)
            .ok()
            .map(|n| n.div_ceil(Constants::MAX_COMPRESSED_BLOCK_SIZE))
            .filter(|&n| n != 0)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "Invalid BGZF buffer size"))?;
        let size = usize::try_from(settings.BUFFER_SIZE)
            .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "Invalid BGZF buffer size"))?;
        Ok(Self::lazy(
            Box::new(move || {
                if size == 0 {
                    Bgzf::withOptions(input, false, factory)
                } else {
                    Bgzf::withOptions(BufReader::with_capacity(size, input), false, factory)
                }
            }),
            None,
            depth,
        ))
    }
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self::fromSeekable(SeekablePathStream::new(path)?))
    }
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
    pub fn fromSeekable(stream: impl SeekableStream + Send + 'static) -> Self {
        Self::fromSeekableWithInflaterFactory(stream, BlockGunzipper::getDefaultInflaterFactory())
    }
    pub fn fromSeekableWithInflaterFactory(
        stream: impl SeekableStream + Send + 'static,
        factory: InflaterFactory,
    ) -> Self {
        let file = FileInfo {
            name: stream.getSource().unwrap_or("null").to_owned(),
            length: stream.length().ok(),
        };
        Self::lazy(
            Box::new(move || Bgzf::fromSeekableWithInflaterFactory(stream, factory)),
            Some(file),
            DEPTH,
        )
    }
    pub fn setCheckCrcs(&mut self, check: bool) {
        self.state.get_mut().check.store(check, Ordering::Release);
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
        if block.data.len() > 1 << 16 {
            return None;
        }
        let remaining = block.data.get(state.offset..)?;
        let (length, value) = select(remaining)?;
        if length > remaining.len() {
            return None;
        }
        state.offset += length;
        Some(value)
    }

    pub fn available(&self) -> io::Result<i32> {
        Ok(self.state.borrow_mut().available()? as i32)
    }
    pub fn endOfBlock(&self) -> bool {
        self.state.borrow().end()
    }
    pub fn getFilePointer(&self) -> i64 {
        self.state.borrow().pointer()
    }
    pub fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }
    pub fn seek(&mut self, position: i64) -> io::Result<()> {
        let state = self.state.get_mut();
        let result = state.seek(position);
        // The foreground block can survive a failed worker seek.
        state.forget_kind();
        result
    }
    pub fn seekWithIndex(&mut self, index: &GZIIndex, offset: i64) -> io::Result<()> {
        self.state.get_mut().forget_kind();
        let point = index
            .getVirtualOffsetForSeek(offset)
            .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
        self.seek(point)
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.state.get_mut().close()
    }
    pub fn read(&mut self) -> io::Result<i32> {
        let state = self.state.get_mut();
        if state.available()? == 0 {
            return Ok(-1);
        }
        let byte = state.remaining()[0];
        state.offset += 1;
        Ok(i32::from(byte))
    }
    pub fn readBuffer(&mut self, data: &mut [u8]) -> io::Result<i32> {
        let length = i32::try_from(data.len())
            .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "Buffer too large"))?;
        self.readRange(data, 0, length)
    }
    /// Fill across members, advancing the pointer for each successful copy
    /// even when a later member in the same request fails.
    pub fn readRange(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        let state = self.state.get_mut();
        let mut copied = 0;
        while copied < length {
            let n = state.available()?.min((length - copied) as usize);
            if n == 0 {
                return Ok(if copied == 0 { -1 } else { copied });
            }
            let first = i64::from(offset) + i64::from(copied);
            let slot = usize::try_from(first)
                .ok()
                .and_then(|start| data.get_mut(start..))
                .and_then(|tail| tail.get_mut(..n))
                .ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidInput, "ArrayIndexOutOfBoundsException")
                })?;
            slot.copy_from_slice(&state.remaining()[..n]);
            state.offset += n;
            copied += n as i32;
        }
        Ok(copied)
    }
    pub fn readLine(&mut self) -> io::Result<Option<String>> {
        let state = self.state.get_mut();
        if state.available()? == 0 {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        loop {
            let tail = state.remaining();
            let len = tail
                .iter()
                .position(|&b| b == b'\n' || b == b'\r')
                .unwrap_or(tail.len());
            bytes.extend_from_slice(&tail[..len]);
            let separator = tail.get(len).copied();
            state.offset += len + usize::from(separator.is_some());
            let available = state.available()?;
            if let Some(end) = separator {
                if end == b'\r' && available != 0 && state.remaining()[0] == b'\n' {
                    state.offset += 1;
                    state.available()?;
                }
                break;
            }
            if available == 0 {
                break;
            }
        }
        Ok(Some(decode_utf8(bytes)))
    }
    pub const fn getFileBlock(position: i64) -> i64 {
        Bgzf::getFileBlock(position)
    }
    pub fn isValidFile(stream: &mut (impl CramInput + ?Sized)) -> io::Result<bool> {
        Bgzf::isValidFile(stream)
    }
    pub fn checkTermination(path: impl AsRef<Path>) -> io::Result<FileTermination> {
        Bgzf::checkTermination(path)
    }
    pub fn checkTerminationChannel(
        channel: &mut (impl Read + Seek + ?Sized),
    ) -> io::Result<FileTermination> {
        Bgzf::checkTerminationChannel(channel)
    }
    pub fn assertNonDefectiveFile(path: impl AsRef<Path>) -> io::Result<()> {
        Bgzf::assertNonDefectiveFile(path)
    }
    pub fn assertNonDefectivePath(path: impl AsRef<Path>) -> io::Result<()> {
        Bgzf::assertNonDefectivePath(path)
    }
}
impl Drop for AsyncBlockCompressedInputStream {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
impl LocationAware for AsyncBlockCompressedInputStream {
    fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }
}
impl CramInput for AsyncBlockCompressedInputStream {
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
impl Read for AsyncBlockCompressedInputStream {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let state = self.state.get_mut();
        let available = if self.text_reads {
            text_available(state.block_kind(), || {
                let n = state.available();
                (n, state.block_kind())
            })?
        } else {
            state.available()?
        };
        let n = available.min(data.len());
        data[..n].copy_from_slice(&state.remaining()[..n]);
        state.offset += n;
        Ok(n)
    }
}

#[cfg(test)]
mod buffered_tests {
    use super::*;

    #[test]
    fn member_size_limit_and_failed_lookahead_preserve_the_cursor() {
        for size in [0, 1, 65535, 65536, 65537] {
            let mut input = AsyncBlockCompressedInputStream::new(io::empty());
            assert!(input.takeBuffered(|_| Some((0, ()))).is_none());
            input.state.get_mut().current = Some(Block {
                data: vec![7; size],
                kind: if size == 0 {
                    BlockKind::Empty
                } else {
                    BlockKind::Member
                },
                start: 0,
                next: 1 << 16,
                exception: None,
            });
            assert!(input.takeBuffered(|_| Some((size + 1, ()))).is_none());
            assert_eq!(input.getFilePointer(), 0);
            let byte = input.takeBuffered(|b| Some((1, *b.first()?)));
            if size == 0 || size > 65536 {
                assert_eq!(byte, None);
                assert_eq!(input.getFilePointer(), 0);
            } else {
                assert_eq!(byte, Some(7));
                assert_eq!(
                    input.takeBuffered(|b| Some((b.len(), b.len()))),
                    Some(size - 1)
                );
                assert_eq!(input.getFilePointer(), 1 << 16);
            }
            assert!(input.state.get_mut().worker.is_none());
        }
    }
}
