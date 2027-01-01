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

//! BGZF compression with virtual file pointers and optional GZI indexing.
//! Call `close` explicitly. Dropping the stream does not finish a partial block.
#![allow(non_snake_case)]

use super::zip::LibdeflateDeflater;
use super::{
    zip::DeflaterFactory, BlockCompressedFilePointerUtil as Pointer,
    BlockCompressedStreamConstants as C, GZIIndexer, LocationAware,
};
use std::{
    fs::File,
    io::{self, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicI32, Ordering},
        RwLock,
    },
};

#[cfg(feature = "scoped-bgzf")]
type Callback = fn(i32, &[u8], &mut [u8]) -> io::Result<usize>;
#[cfg(feature = "scoped-bgzf")]
thread_local! {
    static OVERRIDE: std::cell::Cell<Option<Callback>> = const { std::cell::Cell::new(None) };
}
#[cfg(feature = "scoped-bgzf")]
enum Encoder {
    Standard(LibdeflateDeflater),
    Custom(Callback),
}
#[cfg(not(feature = "scoped-bgzf"))]
type Encoder = LibdeflateDeflater;

static LEVEL: AtomicI32 = AtomicI32::new(C::DEFAULT_COMPRESSION_LEVEL);
static FACTORY: RwLock<DeflaterFactory> = RwLock::new(DeflaterFactory::new());

/// Identifies the two input cases of `maybeBgzfWrapOutputStream` without
/// requiring a borrowed Rust writer to implement runtime type identification.
pub enum BgzfOutput<'a> {
    Plain(Box<dyn Write + 'a>),
    Wrapped(Box<BlockCompressedOutputStream<'a>>),
}

impl<'a> BgzfOutput<'a> {
    pub fn plain(output: impl Write + 'a) -> Self {
        Self::Plain(Box::new(output))
    }
}

impl<'a> From<BlockCompressedOutputStream<'a>> for BgzfOutput<'a> {
    fn from(output: BlockCompressedOutputStream<'a>) -> Self {
        Self::Wrapped(Box::new(output))
    }
}

// Each worker owns a compressor, never the destination, digest or file
// position. A stream shares its block budget across all lanes, including
// completed members still waiting for an earlier member to be written.
struct Member {
    raw: Vec<u8>,
    compressed: Vec<u8>,
    len: usize,
}
impl Member {
    fn empty() -> Self {
        let mut compressed = vec![0; C::MAX_COMPRESSED_BLOCK_SIZE];
        compressed[..C::BLOCK_LENGTH_OFFSET].copy_from_slice(&C::GZIP_BLOCK_PREAMBLE);
        Self {
            raw: Vec::with_capacity(C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE),
            compressed,
            len: 0,
        }
    }
}
struct DeflateLane {
    submit: std::sync::mpsc::Sender<Member>,
    result: std::sync::mpsc::Receiver<io::Result<Member>>,
    worker: std::thread::JoinHandle<()>,
}
struct OrderedMembers {
    // Capacity is independent of worker count. Use the actual CPU quota
    // and affinity of the writer at pool creation, once per stream.
    block_limit: usize,
    lanes: Vec<DeflateLane>,
    first: usize,
    pending: usize,
    spare: Vec<Member>,
}
impl Drop for OrderedMembers {
    fn drop(&mut self) {
        for DeflateLane {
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
impl OrderedMembers {
    fn new(
        count: usize,
        level: i32,
        factory: DeflaterFactory,
        #[cfg(feature = "scoped-bgzf")] callback: Option<Callback>,
    ) -> Option<Box<Self>> {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let mut q = Self {
            block_limit: cores.saturating_mul(2),
            lanes: Vec::new(),
            first: 0,
            pending: 0,
            spare: Vec::new(),
        };
        for i in 0..count {
            let (submit, input) = std::sync::mpsc::channel::<Member>();
            let (send, result) = std::sync::mpsc::channel();
            let (init, ready) = std::sync::mpsc::sync_channel(0);
            let worker = std::thread::Builder::new()
                .name(format!("bam-deflate-{i}"))
                .spawn(move || {
                    let create = || {
                        BlockCompressedOutputStream::withDeflaterFactory(
                            io::sink(),
                            None,
                            level,
                            factory,
                        )
                    };
                    #[cfg(feature = "scoped-bgzf")]
                    let create = move || match callback {
                        Some(f) => BlockCompressedOutputStream::withScopedBgzfEncoder(f, create),
                        None => create(),
                    };
                    let Ok(mut encoder) = create() else {
                        return;
                    };
                    if init.send(()).is_err() {
                        return;
                    }
                    while let Ok(mut m) = input.recv() {
                        std::mem::swap(&mut encoder.raw, &mut m.raw);
                        std::mem::swap(&mut encoder.block, &mut m.compressed);
                        let result = encoder.encode();
                        std::mem::swap(&mut encoder.raw, &mut m.raw);
                        std::mem::swap(&mut encoder.block, &mut m.compressed);
                        m.len = encoder.block_len;
                        if send.send(result.map(|_| m)).is_err() {
                            break;
                        }
                    }
                })
                .ok()?;
            q.lanes.push(DeflateLane {
                submit,
                result,
                worker,
            });
            ready.recv().ok()?;
        }
        Some(Box::new(q))
    }
    fn commit(&mut self, out: &mut BlockCompressedOutputStream<'_>) -> io::Result<Member> {
        let mut member = self.lanes[self.first]
            .result
            .recv()
            .map_err(|_| io::Error::other("BGZF encoder stopped"))??;
        self.first = (self.first + 1) % self.lanes.len();
        self.pending -= 1;
        Pointer::makeFilePointerAtStart(out.address + member.len as i64).map_err(invalid)?;
        std::mem::swap(&mut out.block, &mut member.compressed);
        out.block_len = member.len;
        if let Err(e) = out.send_block() {
            // Keep the original full member and short-write cursor. Later
            // speculative members were never visible to the destination.
            out.raw = member.raw;
            return Err(e);
        }
        out.address += member.len as i64;
        out.written = 0;
        out.block_len = 0;
        member.raw.clear();
        Ok(member)
    }
    fn push(&mut self, out: &mut BlockCompressedOutputStream<'_>) -> io::Result<()> {
        let mut member = if self.pending >= self.block_limit {
            self.commit(out)?
        } else {
            Member::empty()
        };
        std::mem::swap(&mut member.raw, &mut out.raw);
        let i = (self.first + self.pending) % self.lanes.len();
        self.lanes[i]
            .submit
            .send(member)
            .map_err(|_| io::Error::other("BGZF encoder stopped"))?;
        self.pending += 1;
        Ok(())
    }
}

/// A BGZF writer. The destination and optional index can be owned or borrowed.
/// Use `&mut Vec<u8>` to retain in-memory output once the stream goes out of scope.
pub struct BlockCompressedOutputStream<'a> {
    output: Option<Box<dyn Write + 'a>>,
    file: Option<PathBuf>,
    indexer: Option<GZIIndexer<Box<dyn Write + 'a>>>,
    compressor: Encoder,
    configuration: (i32, DeflaterFactory),
    members: Option<Box<OrderedMembers>>,
    preview: Option<Box<OrderedMembers>>,
    raw: Vec<u8>,
    block: Vec<u8>,
    address: i64,
    // Retain partial writes until a complete block is on the destination.
    block_len: usize,
    written: usize,
    deferred_error: Option<io::Error>,
    closing: Option<bool>,
    pub(super) terminatorless: bool,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message.into())
}

fn closed() -> io::Error {
    io::Error::new(ErrorKind::BrokenPipe, "Stream closed")
}

impl<'a> BlockCompressedOutputStream<'a> {
    #[cfg(feature = "scoped-bgzf")]
    pub fn checkEncoderLibrary(path: &Path, expected: &str) -> io::Result<()> {
        use sha2::{Digest, Sha256};
        if format!("{:x}", Sha256::digest(std::fs::read(path)?)) != expected {
            return Err(io::Error::other("Unexpected BGZF encoder library"));
        }
        Ok(())
    }

    #[cfg(feature = "scoped-bgzf")]
    pub(in crate::htsjdk::samtools) fn scopedBgzfEncoder() -> Option<Callback> {
        OVERRIDE.get()
    }

    /// Override streams created in this scope, including delegated BAM writers.
    /// The callback receives a level in 0..=9, with -1 resolved to the
    /// same default level as LibdeflateDeflater::new at construction.
    /// A zero-length result requests a stored block for an incompressible member.
    #[cfg(feature = "scoped-bgzf")]
    pub fn withScopedBgzfEncoder<T>(encoder: Callback, body: impl FnOnce() -> T) -> T {
        struct Restore(Option<Callback>);
        impl Drop for Restore {
            fn drop(&mut self) {
                OVERRIDE.set(self.0);
            }
        }
        let _guard = Restore(OVERRIDE.replace(Some(encoder)));
        body()
    }

    pub fn setDefaultCompressionLevel(level: i32) -> Result<(), String> {
        if !(0..=9).contains(&level) {
            return Err(format!("Invalid compression level: {level}"));
        }
        LEVEL.store(level, Ordering::Relaxed);
        Ok(())
    }

    pub fn getDefaultCompressionLevel() -> i32 {
        LEVEL.load(Ordering::Relaxed)
    }

    pub fn setDefaultDeflaterFactory(
        factory: impl Into<Option<DeflaterFactory>>,
    ) -> Result<(), &'static str> {
        let factory = factory.into().ok_or("null deflaterFactory")?;
        *FACTORY.write().unwrap_or_else(|e| e.into_inner()) = factory;
        Ok(())
    }

    pub fn getDefaultDeflaterFactory() -> DeflaterFactory {
        *FACTORY.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::createWithCompressionLevel(path, Self::getDefaultCompressionLevel())
    }

    pub fn createWithCompressionLevel(path: impl AsRef<Path>, level: i32) -> io::Result<Self> {
        Self::createWithDeflaterFactory(path, level, Self::getDefaultDeflaterFactory())
    }

    pub fn createWithDeflaterFactory(
        path: impl AsRef<Path>,
        level: i32,
        factory: DeflaterFactory,
    ) -> io::Result<Self> {
        let path = path.as_ref();
        let output = BufWriter::with_capacity(128 * 1024, File::create(path)?);
        Self::withDeflaterFactory(output, Some(path), level, factory)
    }

    /// Supply the optional file path to check the terminator after closing a regular file.
    pub fn new(output: impl Write + 'a, file: Option<&Path>) -> io::Result<Self> {
        Self::withCompressionLevel(output, file, Self::getDefaultCompressionLevel())
    }

    pub fn withCompressionLevel(
        output: impl Write + 'a,
        file: Option<&Path>,
        level: i32,
    ) -> io::Result<Self> {
        Self::withDeflaterFactory(output, file, level, Self::getDefaultDeflaterFactory())
    }

    pub fn withDeflaterFactory(
        output: impl Write + 'a,
        file: Option<&Path>,
        level: i32,
        factory: DeflaterFactory,
    ) -> io::Result<Self> {
        #[cfg(feature = "scoped-bgzf")]
        let (compressor, level) = match OVERRIDE.get() {
            Some(encoder) => {
                let level = match level {
                    -1 => flate2::Compression::default().level() as i32,
                    0..=9 => level,
                    _ => return Err(invalid("invalid compression level")),
                };
                (Encoder::Custom(encoder), level)
            }
            None => (
                Encoder::Standard(factory.makeDeflater(level, true).map_err(invalid)?),
                level,
            ),
        };
        #[cfg(not(feature = "scoped-bgzf"))]
        let compressor = factory.makeDeflater(level, true).map_err(invalid)?;
        let mut block = vec![0; C::MAX_COMPRESSED_BLOCK_SIZE];
        block[..C::BLOCK_LENGTH_OFFSET].copy_from_slice(&C::GZIP_BLOCK_PREAMBLE);
        Ok(Self {
            output: Some(Box::new(output)),
            file: file.map(Path::to_path_buf),
            indexer: None,
            compressor,
            configuration: (level, factory),
            members: None,
            preview: None,
            raw: Vec::with_capacity(C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE),
            block,
            address: 0,
            block_len: 0,
            written: 0,
            deferred_error: None,
            closing: None,
            terminatorless: false,
        })
    }

    /// Pass `BgzfOutput::plain(writer)` for a new destination, or an existing
    /// BGZF stream directly to retain its state and original file association.
    pub fn maybeBgzfWrapOutputStream(
        location: Option<&Path>,
        output: impl Into<BgzfOutput<'a>>,
    ) -> io::Result<Self> {
        match output.into() {
            BgzfOutput::Plain(writer) => Self::new(writer, location),
            BgzfOutput::Wrapped(stream) => Ok(*stream),
        }
    }

    /// The first block can still be buffered. Once a block has been emitted
    /// the indexer would miss its starting position, so attachment fails.
    /// The upstream indexer includes the initial (0, 0) pair explicitly.
    pub fn addIndexer(&mut self, output: impl Write + 'a) -> io::Result<()> {
        self.attach_indexer(output, false)
    }

    /// Write a loadable .gzi with checked 64-bit logical offsets and
    /// an implicit initial block. Call before the first block is emitted.
    pub(crate) fn addIndexer64(&mut self, output: impl Write + 'a) -> io::Result<()> {
        self.attach_indexer(output, true)
    }

    fn attach_indexer(&mut self, output: impl Write + 'a, wide: bool) -> io::Result<()> {
        if self.address != 0 {
            return Err(invalid("Cannot add gzi indexer if this BlockCompressedOutput stream has already written Gzipped blocks"));
        }
        let output: Box<dyn Write + 'a> = Box::new(output);
        self.indexer = Some(if wide {
            GZIIndexer::for_stream64(output)
        } else {
            GZIIndexer::new(output)
        });
        Ok(())
    }

    pub fn getFilePointer(&self) -> i64 {
        // Emission bounds the address to 48 bits and each raw block fits in 16.
        (self.address << 16) | self.raw.len() as i64
    }

    pub fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }

    /// Java's whole-array overload consumes the entire slice on success.
    pub fn write(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let n = self.prepare_write(bytes.len())?;
            self.append(&bytes[..n])?;
            bytes = &bytes[n..];
        }
        Ok(())
    }

    pub fn writeRange(&mut self, bytes: &[u8], mut start: i32, mut count: i32) -> io::Result<()> {
        while count > 0 {
            let n = self.prepare_write(count as usize)?;
            // System.arraycopy checks each chunk separately.
            let chunk = bytes
                .get(start as usize..)
                .and_then(|tail| tail.get(..n))
                .ok_or_else(|| invalid("ArrayIndexOutOfBoundsException"))?;
            self.append(chunk)?;
            start = start.wrapping_add(n as i32);
            count -= n as i32;
        }
        Ok(())
    }

    pub fn writeByte(&mut self, byte: i32) -> io::Result<()> {
        self.write(&[byte as u8])
    }

    fn check_open(&mut self) -> io::Result<()> {
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        if self.closing.is_some() || self.output.is_none() {
            return Err(closed());
        }
        Ok(())
    }

    /// Bytes a BAM encoder can append without triggering I/O, including
    /// deferred errors. Leave the byte that completes this block to Write.
    fn in_block_room(&self) -> usize {
        if self.deferred_error.is_some()
            || self.closing.is_some()
            || self.output.is_none()
            || self.block_len != 0
        {
            return 0;
        }
        (C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE - 1).saturating_sub(self.raw.len())
    }

    pub(crate) fn record_writer(&mut self) -> RecordWriter<'_, 'a> {
        RecordWriter {
            room: self.in_block_room(),
            stream: self,
        }
    }

    fn prepare_write(&mut self, requested: usize) -> io::Result<usize> {
        self.check_open()?;
        if self.block_len != 0 || self.raw.len() == C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE {
            self.deflate_block()?;
        }
        Ok(requested.min(C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE - self.raw.len()))
    }

    fn append(&mut self, data: &[u8]) -> io::Result<()> {
        self.raw.extend_from_slice(data);
        if self.raw.len() == C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE {
            self.deflate_block()?;
        }
        Ok(())
    }

    fn encode(&mut self) -> io::Result<()> {
        let payload = &mut self.block
            [C::BLOCK_HEADER_LENGTH..C::MAX_COMPRESSED_BLOCK_SIZE - C::BLOCK_FOOTER_LENGTH];
        fn standard(c: &mut LibdeflateDeflater, raw: &[u8], out: &mut [u8]) -> io::Result<usize> {
            c.reset();
            c.finish();
            let n = c.deflate(raw, out)?;
            Ok(if c.finished() { n } else { 0 })
        }
        #[cfg(feature = "scoped-bgzf")]
        let n = match &mut self.compressor {
            Encoder::Standard(c) => standard(c, &self.raw, payload)?,
            Encoder::Custom(f) => f(self.configuration.0, &self.raw, payload)?,
        };
        #[cfg(not(feature = "scoped-bgzf"))]
        let n = standard(&mut self.compressor, &self.raw, payload)?;
        if n > payload.len() {
            return Err(io::Error::other("Invalid BGZF payload length"));
        }
        let size = if n != 0 {
            n
        } else {
            // A single final DEFLATE stored block always fits. Retain the
            // original boundary so pointers already handed out remain valid.
            let len = self.raw.len() as u16;
            payload[0] = 1;
            payload[1..3].copy_from_slice(&len.to_le_bytes());
            payload[3..5].copy_from_slice(&(!len).to_le_bytes());
            payload[5..5 + self.raw.len()].copy_from_slice(&self.raw);
            5 + self.raw.len()
        };
        self.finish_member(size)
    }

    fn finish_member(&mut self, size: usize) -> io::Result<()> {
        let footer = C::BLOCK_HEADER_LENGTH + size;
        let total = footer + C::BLOCK_FOOTER_LENGTH;
        Pointer::makeFilePointerAtStart(self.address + total as i64).map_err(invalid)?;
        self.block[C::BLOCK_LENGTH_OFFSET..C::BLOCK_HEADER_LENGTH]
            .copy_from_slice(&((total - 1) as u16).to_le_bytes());
        self.block[footer..footer + 4].copy_from_slice(&crc32fast::hash(&self.raw).to_le_bytes());
        self.block[footer + 4..total].copy_from_slice(&(self.raw.len() as u32).to_le_bytes());
        self.block_len = total;
        Ok(())
    }

    fn send_block(&mut self) -> io::Result<()> {
        let writer = self.output.as_mut().ok_or_else(closed)?;
        while self.written < self.block_len {
            match writer.write(&self.block[self.written..self.block_len]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        ErrorKind::WriteZero,
                        "failed to write BGZF block",
                    ))
                }
                Ok(n) => self.written += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    // During a private indexed batch the encoder owns the uncompressed
    // tail. Submit a completed block as soon as it is available. Only
    // the consumer can advance the actual address or touch the sink.
    pub(in crate::htsjdk::samtools) fn take_index_tail(&mut self) -> Option<Vec<u8>> {
        // If the last accepted byte filled a block but its write failed,
        // preserve the entire raw block and short-write cursor. The next
        // actual write (or close) must see that deferred error in order.
        if self.deferred_error.is_some() || self.block_len != 0 {
            return None;
        }
        Some(std::mem::take(&mut self.raw))
    }
    pub(in crate::htsjdk::samtools) fn preview_limit(&self) -> usize {
        self.preview.as_ref().map_or(1, |q| q.block_limit)
    }
    pub(in crate::htsjdk::samtools) fn queue_index_block(&mut self, block: &[u8]) -> bool {
        if self.deferred_error.is_some() || self.block_len != 0 {
            return false;
        }
        let Some(q) = &mut self.preview else {
            return false;
        };
        if q.pending >= q.block_limit {
            return false;
        }
        let mut member = q.spare.pop().unwrap_or_else(Member::empty);
        member.raw.clear();
        member.raw.extend_from_slice(block);
        let lane = (q.first + q.pending) % q.lanes.len();
        if q.lanes[lane].submit.send(member).is_err() {
            return false;
        }
        q.pending += 1;
        true
    }
    // Bytes in the batch remain immutable up to the last submitted
    // boundary. No speculative copy or comparison during index replay.
    pub(in crate::htsjdk::samtools) fn index_position(
        &mut self,
        data: &[u8],
        consumed: &mut usize,
        end: usize,
    ) -> io::Result<i64> {
        const SIZE: usize = C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE;
        self.check_open()?;
        while end - *consumed >= SIZE {
            let mut q = self.preview.take().expect("indexed compression");
            let result = if q.pending != 0 {
                q.commit(self).map(|member| q.spare.push(member))
            } else {
                // Oversized records can exceed the entire worker window.
                self.raw
                    .extend_from_slice(&data[*consumed..*consumed + SIZE]);
                self.deflate_block()
            };
            self.preview = Some(q);
            *consumed += SIZE;
            if let Err(e) = result {
                if self.raw.is_empty() {
                    self.raw
                        .extend_from_slice(&data[*consumed - SIZE..*consumed]);
                }
                // Write::write accepts the last byte of a full block.
                // Raise its pending error on the next write or close.
                if *consumed == end {
                    self.deferred_error = Some(e);
                    return Ok(self.getFilePointer());
                }
                return Err(e);
            }
        }
        Ok((self.address << 16) | (end - *consumed) as i64)
    }
    pub(in crate::htsjdk::samtools) fn return_index_tail(
        &mut self,
        mut data: Vec<u8>,
        consumed: usize,
        end: usize,
    ) {
        if self.raw.is_empty() {
            data.copy_within(consumed..end, 0);
            data.truncate(end - consumed);
            self.raw = data;
        }
    }
    pub(in crate::htsjdk::samtools) fn start_preview(&mut self, n: usize) -> bool {
        if n >= 2
            && self.members.is_none()
            && self.indexer.is_none()
            && self.block_len == 0
            && self.deferred_error.is_none()
        {
            self.preview = self.ordered_members(n);
        }
        self.preview.is_some()
    }
    pub(in crate::htsjdk::samtools) fn stop_preview(&mut self) {
        self.preview = None;
    }
    pub(in crate::htsjdk::samtools) fn preview_blocks(&mut self, mut data: &[u8]) {
        let Some(q) = &mut self.preview else { return };
        if self.block_len != 0 || self.deferred_error.is_some() {
            return;
        }
        // The same sorted window grows until replay begins. Skip members
        // already submitted and account for the tail preceding this window.
        let mut prefix = &self.raw[..];
        if q.pending != 0 {
            let sent = q.pending * C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE - prefix.len();
            let Some(remaining) = data.get(sent..) else {
                return;
            };
            data = remaining;
            prefix = &[];
        }
        while q.pending < q.block_limit {
            let n = C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE - prefix.len();
            if data.len() < n {
                break;
            }
            let mut m = q.spare.pop().unwrap_or_else(Member::empty);
            m.raw.clear();
            m.raw.extend_from_slice(prefix);
            m.raw.extend_from_slice(&data[..n]);
            prefix = &[];
            data = &data[n..];
            let lane = (q.first + q.pending) % q.lanes.len();
            if q.lanes[lane].submit.send(m).is_err() {
                break;
            }
            q.pending += 1;
        }
    }
    fn accept_preview(&mut self) -> bool {
        let Some(q) = &mut self.preview else {
            return false;
        };
        if q.pending == 0 {
            return false;
        }
        let candidate = q.lanes[q.first].result.recv();
        q.first = (q.first + 1) % q.lanes.len();
        q.pending -= 1;
        let Ok(Ok(mut m)) = candidate else {
            return false;
        };
        // A miss or a failed worker always retries with the normal compressor.
        let hit = m.raw == self.raw
            && Pointer::makeFilePointerAtStart(self.address + m.len as i64).is_ok();
        if hit {
            std::mem::swap(&mut self.block, &mut m.compressed);
            self.block_len = m.len;
        }
        q.spare.push(m);
        hit
    }

    fn ordered_members(&self, n: usize) -> Option<Box<OrderedMembers>> {
        OrderedMembers::new(
            n.min(31),
            self.configuration.0,
            self.configuration.1,
            // Inherit the original encoder even if a caller closes the
            // stream after its creation scope has already ended.
            #[cfg(feature = "scoped-bgzf")]
            match &self.compressor {
                Encoder::Custom(f) => Some(*f),
                Encoder::Standard(_) => None,
            },
        )
    }

    pub(crate) fn begin_sorted_members(&mut self, n: usize) {
        if n >= 2 && self.indexer.is_none() && self.block_len == 0 && self.deferred_error.is_none()
        {
            self.members = self.ordered_members(n);
        }
    }
    // Flush just the submitted members. A partial final block must stay
    // buffered until close, including on an abandoned sorted output.
    pub(crate) fn end_sorted_members(&mut self) -> io::Result<()> {
        if let Some(mut q) = self.members.take() {
            while q.pending > 0 {
                let last = q.pending == 1 && self.raw.is_empty();
                if let Err(e) = q.commit(self) {
                    // A final byte filling the last block is accepted before
                    // Write can report failure. The next flush owns this error.
                    if last {
                        self.deferred_error = Some(e);
                        return Ok(());
                    }
                    return Err(e);
                }
            }
        } else if let Some(error) = self.deferred_error.take() {
            // Submission of a later full block discovered a previous failure.
            return Err(error);
        }
        Ok(())
    }
    fn deflate_block(&mut self) -> io::Result<()> {
        if self.raw.is_empty() {
            return Ok(());
        }
        if let Some(mut q) = self.members.take() {
            q.push(self)?;
            self.members = Some(q);
            return Ok(());
        }
        if self.block_len == 0 && !self.accept_preview() {
            self.encode()?;
        }
        self.send_block()?;
        if let Some(indexer) = &mut self.indexer {
            indexer
                .addGzipBlock(self.address, self.raw.len() as i64)
                .map_err(invalid)?;
        }
        self.address += self.block_len as i64;
        self.written = 0;
        self.block_len = 0;
        self.raw.clear();
        Ok(())
    }

    /// Force a partial block, changing the block boundaries of the output.
    pub fn flush(&mut self) -> io::Result<()> {
        self.check_open()?;
        self.deflate_block()?;
        self.output.as_mut().ok_or_else(closed)?.flush()
    }

    /// Finish the final data block, append the canonical terminator, and close
    /// the indexer. Borrowed writers are flushed and remain owned by the caller.
    pub fn close(&mut self) -> io::Result<()> {
        if self.terminatorless {
            // The subclass bypasses the base class's indexer close as well.
            if self.output.is_some() && self.closing.is_none() {
                self.flush()?;
                self.output.take();
                return Ok(());
            }
        }
        self.closeWithTerminator(self.closing.unwrap_or(true))
    }

    /// Java's explicit close(boolean) always finishes the index, even when the
    /// empty terminal member is omitted. The member never advances the pointer.
    pub fn closeWithTerminator(&mut self, write_terminator: bool) -> io::Result<()> {
        if self.output.is_none() {
            return Ok(());
        }
        if let Some(previous) = self.closing {
            if previous != write_terminator {
                return Err(invalid("Cannot change the terminator during close"));
            }
        } else {
            self.flush()?;
            self.closing = Some(write_terminator);
            if write_terminator {
                self.block_len = C::EMPTY_GZIP_BLOCK.len();
                self.block[..self.block_len].copy_from_slice(&C::EMPTY_GZIP_BLOCK);
            }
        }
        if write_terminator {
            self.send_block()?;
            self.output.as_mut().ok_or_else(closed)?.flush()?;
        }
        self.output.take();
        if let Some(indexer) = &mut self.indexer {
            indexer.close()?;
        }
        if write_terminator {
            if let Some(path) = self.file.as_deref().filter(|p| p.is_file()) {
                Self::verify_terminator(path)?;
            }
        }
        Ok(())
    }

    fn verify_terminator(path: &Path) -> io::Result<()> {
        let mut file = File::open(path)?;
        let mut tail = [0; C::EMPTY_GZIP_BLOCK.len()];
        if file.metadata()?.len() >= tail.len() as u64 {
            file.seek(SeekFrom::End(-(tail.len() as i64)))?;
            file.read_exact(&mut tail)?;
            if tail == C::EMPTY_GZIP_BLOCK {
                return Ok(());
            }
        }
        Err(io::Error::other(format!(
            "Terminator block not found after closing BGZF file {}",
            path.display()
        )))
    }
}

impl LocationAware for BlockCompressedOutputStream<'_> {
    fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }
}

/// A BAM encoder makes many tiny writes. Hold the stream exclusively
/// and append directly to its existing buffer until a block can fill.
/// All I/O, including partial writes and deferred errors, stays in Write.
pub(crate) struct RecordWriter<'a, 'b> {
    stream: &'a mut BlockCompressedOutputStream<'b>,
    room: usize,
}

impl Write for RecordWriter<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.room = 0;
        Write::write(self.stream, bytes)
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() <= self.room {
            // BAM's fixed fields and most numerical tags are 1, 2 or 4
            // bytes. Keep their widths visible to the optimizer so those
            // writes become scalar stores instead of calls to memcpy.
            let raw = &mut self.stream.raw;
            match bytes {
                [a] => raw.push(*a),
                [a, b] => raw.extend_from_slice(&[*a, *b]),
                [a, b, c, d] => raw.extend_from_slice(&[*a, *b, *c, *d]),
                _ => raw.extend_from_slice(bytes),
            }
            self.room -= bytes.len();
            return Ok(());
        }
        self.room = 0;
        self.stream.write_all(bytes)?;
        self.room = self.stream.in_block_room();
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.room = 0;
        self.stream.flush()
    }
}

impl Write for BlockCompressedOutputStream<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let n = self.prepare_write(bytes.len())?;
        if let Err(error) = self.append(&bytes[..n]) {
            // Rust forbids returning an error after accepting bytes. Report
            // the failure on the next write, flush or close, retaining progress.
            self.deferred_error = Some(error);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        BlockCompressedOutputStream::flush(self)
    }
}
