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
    block_compressed_input_stream::{read_all_members, read_members},
    buffered_line_reader::decode_utf8,
    zip::InflaterFactory,
    BlockCompressedFilePointerUtil as Pointer, BlockCompressedInputStream as Bgzf,
    BlockCompressedStreamConstants as Constants, BlockGunzipper, FileTermination, GZIIndex,
    LocationAware, RuntimeIOException,
};
use crate::htsjdk::samtools::{
    cram::io::CramInput,
    seekablestream::{SeekableFileStream, SeekablePathStream, SeekableStream},
    DefaultSettings, Defaults,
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
    start: i64,
    next: i64,
    /// The address behind the member.
    end: i64,
    data: Vec<u8>,
    empty_member: bool,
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
        let exception = result.err();
        if exception.is_some() {
            data.clear();
        }
        Self {
            start,
            next: input.getFilePointer(),
            end: input
                .member_end()
                .unwrap_or(Pointer::getBlockAddress(start)),
            empty_member: data.is_empty() && exception.is_none() && input.is_empty_member(),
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
                            // The caller handles seeks within its current block, and
                            // takes as many members as it needs.
                            let _ = ack.send(input.restart_at(position));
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
    /// What stopped the last call of `Read::read`, if that has given some bytes.
    pending: Option<io::Error>,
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
        self.pending = None;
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
    /// As in the synchronous stream.
    fn decoded_member(&mut self) -> io::Result<Option<(&[u8], &mut usize)>> {
        self.available()?;
        let block = self.current.as_ref();
        let block = block.filter(|b| !b.data.is_empty() || b.empty_member);
        Ok(block.map(|b| (b.data.as_slice(), &mut self.offset)))
    }
    fn remaining(&self) -> &[u8] {
        self.current
            .as_ref()
            .map_or(&[], |b| &b.data[self.offset..])
    }
    fn available(&mut self) -> io::Result<usize> {
        if let Some(error) = self.pending.take() {
            return Err(error);
        }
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
    fn pointer(&self) -> Result<i64, String> {
        let Some(block) = self.current.as_ref() else {
            return Ok(0);
        };
        if self.offset > 0 && self.end() {
            Ok(block.next)
        } else {
            Pointer::makeFilePointer(Pointer::getBlockAddress(block.start), self.offset as i32)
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
            self.worker()?.seek(Pointer::getBlockAddress(position))?;
            self.pending = None;
            let reuse = self.current.take().map_or_else(Vec::new, |b| b.data);
            self.offset = 0;
            // As in HTSJDK, `available` goes on to the next member if this one has no data, and
            // an error of this one is lost.
            self.current = Some(self.worker()?.next(reuse)?);
            self.available()?;
        }
        let block = self.current.as_ref().ok_or_else(disconnected)?;
        let file = self.file.as_ref().ok_or_else(disconnected)?;
        let eof = file.length.map_or(block.data.is_empty(), |length| {
            length == block.end || length - block.end == Constants::EMPTY_GZIP_BLOCK.len() as i64
        });
        if offset > block.data.len() || (offset == block.data.len() && !eof) {
            return Err(RuntimeIOException::checked(
                ErrorKind::InvalidInput,
                format!("{}{position} for {}", Bgzf::INVALID_FILE_PTR_MSG, file.name),
            ));
        }
        self.pending = None;
        self.offset = offset;
        Ok(())
    }
}

pub struct AsyncBlockCompressedInputStream {
    state: RefCell<State>,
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
            state: RefCell::new(State {
                open: Some(open),
                worker: None,
                check: Arc::new(AtomicBool::new(false)),
                depth,
                file,
                current: None,
                pending: None,
                offset: 0,
                closed: false,
            }),
        }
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
    pub fn available(&self) -> io::Result<i32> {
        Ok(self.state.borrow_mut().available()? as i32)
    }
    pub fn endOfBlock(&self) -> bool {
        self.state.borrow().end()
    }
    /// Panics where [Self::tryFilePointer] returns an error.
    pub fn getFilePointer(&self) -> i64 {
        self.tryFilePointer().unwrap_or_else(|e| panic!("{e}"))
    }
    /// See [Bgzf::tryFilePointer].
    pub fn tryFilePointer(&self) -> Result<i64, String> {
        self.state.borrow().pointer()
    }
    pub fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }
    pub fn seek(&mut self, position: i64) -> io::Result<()> {
        self.state.get_mut().seek(position)
    }
    pub fn seekWithIndex(&mut self, index: &GZIIndex, offset: i64) -> io::Result<()> {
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
    fn tryPosition(&self) -> io::Result<i64> {
        self.tryFilePointer().map_err(Bgzf::position_error)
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
/// The same reads as in the synchronous stream.
impl Read for AsyncBlockCompressedInputStream {
    fn read_to_end(&mut self, dst: &mut Vec<u8>) -> io::Result<usize> {
        read_all_members(self.state.get_mut(), dst, State::decoded_member)
    }

    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        read_members(
            self.state.get_mut(),
            dst,
            State::decoded_member,
            |state, error| state.pending = Some(error),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        seekablestream::SeekableMemoryStream, util::BlockCompressedOutputStream,
    };

    fn member(data: &[u8]) -> Vec<u8> {
        if data.is_empty() {
            return Constants::EMPTY_GZIP_BLOCK.to_vec();
        }
        let mut packed = Vec::new();
        let mut out = BlockCompressedOutputStream::new(&mut packed, None).unwrap();
        out.write(data).unwrap();
        out.closeWithTerminator(false).unwrap();
        drop(out);
        packed
    }

    // A seek to an empty member goes on to the next one, and no further.
    #[test]
    fn seeks_to_adjacent_empty_members_agree_with_the_synchronous_reader() {
        let mut file = Vec::new();
        let mut addresses = Vec::new();
        for data in ["", "", "ab", "", "", "", "cd", "", ""] {
            addresses.push(file.len() as i64);
            file.extend(member(data.as_bytes()));
        }
        addresses.push(file.len() as i64);
        let open = || SeekableMemoryStream::new(file.clone(), "memory");
        let positions = || (addresses.iter()).flat_map(|a| (0..4).map(move |i| (a << 16) + i));
        for first in positions() {
            for second in positions() {
                let mut expected = Bgzf::fromSeekable(open());
                let mut actual = AsyncBlockCompressedInputStream::fromSeekable(open());
                for position in [first, second] {
                    let text = |result: io::Result<()>| result.map_err(|e| e.to_string());
                    let wanted = text(expected.seek(position));
                    assert_eq!(text(actual.seek(position)), wanted, "{first} {second}");
                    let wanted = (expected.getFilePointer(), expected.endOfBlock());
                    let found = (actual.getFilePointer(), actual.endOfBlock());
                    assert_eq!(found, wanted, "{first} {second}");
                }
                let mut rest = [Vec::new(), Vec::new()];
                expected.read_to_end(&mut rest[0]).unwrap();
                actual.read_to_end(&mut rest[1]).unwrap();
                assert_eq!(rest[1], rest[0], "{first} {second}");
            }
        }
    }
}
