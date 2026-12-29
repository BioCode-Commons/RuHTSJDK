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
//!
//! In a long file or pipe the pool of [`super::parallelism`] compresses the blocks. HTSJDK
//! compresses each block when it is full. The two agree as follows.
//!
//! Claim: for every sequence of calls and every number of threads, the destination, the GZI
//! index and the digest receive the same sequence of `write` calls, and `getFilePointer`
//! returns the same values.
//! - The calling thread cuts the blocks, with one rule for both ways.
//! - A member is a function of the data of its block and of the configuration of the stream:
//!   `compress` has no other input, and the deflater is reset for each block. This holds for a
//!   scoped encoder as well, if its result depends on its arguments alone.
//! - Only the calling thread writes. It takes the members in the order of their blocks and
//!   passes each one to `send_block`, as it does without the pool. `flush` and `close` first
//!   write all of them. So does dropping the stream, because without the pool a full block is
//!   written before the next call.
//!
//! Limits: the failure of a write is noticed when the member is written, which can be up to
//! `2 * threads()` blocks later than in HTSJDK. Nothing is written after it, except when the
//! caller tries again: then the stream continues at the byte where it stopped. A caller that
//! has to report another error first asks `settle` for a failure that HTSJDK would have
//! reported by then.
#![allow(non_snake_case)]

use super::{
    closed,
    parallelism::{threads, Ordered},
    zip::{DeflaterFactory, LibdeflateDeflater},
    BlockCompressedFilePointerUtil as Pointer, BlockCompressedStreamConstants as C, GZIIndexer,
    IOUtilError, LocationAware, Log,
};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write},
    ops::Range,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicI32, Ordering},
        Mutex, RwLock,
    },
};

#[cfg(feature = "scoped-bgzf")]
type Callback = fn(i32, &[u8], &mut [u8]) -> io::Result<usize>;
#[cfg(feature = "scoped-bgzf")]
thread_local! {
    static OVERRIDE: std::cell::Cell<Option<Callback>> = const { std::cell::Cell::new(None) };
}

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

/// Blocks at the start of a stream that the calling thread compresses itself. A short
/// output would not gain from the pool.
const FIRST_BLOCKS: u64 = 8;

// Equivalence: EQH-INDEX-MARKS
/// Two marks of neighbouring blocks differ by this much in place of the size of a block.
/// It exceeds 1, so that `areInSameOrAdjacentBlocks` tells the blocks apart as it does with
/// their addresses. It is less than the size of the smallest block, so that a mark always
/// fits into a file pointer.
const MARK_STEP: i64 = 2;

/// What the member of a block depends on besides its data.
#[derive(Clone, Copy)]
struct Configuration {
    level: i32,
    factory: DeflaterFactory,
    #[cfg(feature = "scoped-bgzf")]
    scoped: Option<Callback>,
}

impl Configuration {
    fn new(level: i32, factory: DeflaterFactory) -> io::Result<Self> {
        #[cfg(feature = "scoped-bgzf")]
        if let Some(callback) = OVERRIDE.get() {
            let level = match level {
                -1 => flate2::Compression::default().level() as i32,
                0..=9 => level,
                _ => return Err(invalid("invalid compression level")),
            };
            return Ok(Self {
                level,
                factory,
                scoped: Some(callback),
            });
        }
        Ok(Self {
            level,
            factory,
            #[cfg(feature = "scoped-bgzf")]
            scoped: None,
        })
    }

    fn encoder(self) -> io::Result<Encoder> {
        #[cfg(feature = "scoped-bgzf")]
        if let Some(callback) = self.scoped {
            return Ok(Encoder::Scoped(self.level, callback));
        }
        let deflater = self.factory.makeDeflater(self.level, true);
        Ok(Encoder::Standard(deflater.map_err(invalid)?))
    }

    /// Whether an encoder of `other` does for this.
    fn matches(&self, other: &Self) -> bool {
        #[cfg(feature = "scoped-bgzf")]
        if self.scoped.map(|f| f as usize) != other.scoped.map(|f| f as usize) {
            return false;
        }
        (self.level, self.factory) == (other.level, other.factory)
    }
}

enum Encoder {
    Standard(LibdeflateDeflater),
    #[cfg(feature = "scoped-bgzf")]
    Scoped(i32, Callback),
}

impl Encoder {
    /// The size of the data in `payload`. 0 asks for a stored block.
    fn encode(&mut self, raw: &[u8], payload: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Standard(deflater) => {
                deflater.reset();
                deflater.finish();
                let size = deflater.deflate(raw, payload).unwrap_or(0);
                Ok(if deflater.finished() { size } else { 0 })
            }
            #[cfg(feature = "scoped-bgzf")]
            Self::Scoped(level, callback) => {
                let size = callback(*level, raw, payload)?;
                if size > payload.len() {
                    return Err(io::Error::other("Invalid BGZF payload length"));
                }
                Ok(size)
            }
        }
    }
}

/// What a thread needs to compress blocks for the pool.
struct Compressor {
    configuration: Configuration,
    encoder: Encoder,
    member: Vec<u8>,
}

thread_local! {
    static COMPRESSOR: RefCell<Option<Compressor>> = const { RefCell::new(None) };
}

/// Buffers for the data of blocks on their way to the pool.
static SPARE: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

// Equivalence: EQH-BGZF-POOL
/// The member of a block and the size of its data.
///
/// Finished members can wait long in a file that gets no more data, and hundreds of files can
/// be open. They hold only their own bytes for this reason.
struct Finished {
    member: Vec<u8>,
    raw_len: usize,
    /// Of a scoped encoder. There is no member then.
    error: Option<io::Error>,
}

/// Let the pool compress a block.
fn submit(blocks: &mut Ordered<Finished>, data: &[u8], configuration: Configuration) {
    let spare = || SPARE.lock().unwrap_or_else(|e| e.into_inner());
    // The calling thread keeps its own buffer. It fills it with many small writes, and each
    // line of a shared buffer would first have to come back from the cache of the worker.
    let mut raw = spare().pop().unwrap_or_default();
    raw.clear();
    raw.extend_from_slice(data);
    blocks.submit(move || {
        let (member, error) = COMPRESSOR.with_borrow_mut(|cached| {
            let mut compressor = match cached.take() {
                Some(cached) if cached.configuration.matches(&configuration) => cached,
                _ => Compressor {
                    configuration,
                    // The stream has made an encoder with the same values before.
                    encoder: configuration.encoder().expect("valid compression level"),
                    member: new_member(),
                },
            };
            let size = compress(&mut compressor.encoder, &raw, &mut compressor.member);
            let member = size.map(|size| compressor.member[..size].to_vec());
            *cached = Some(compressor);
            match member {
                Ok(member) => (member, None),
                Err(error) => (Vec::new(), Some(error)),
            }
        });
        let raw_len = raw.len();
        let mut spare = spare();
        if spare.len() < 2 * threads() {
            spare.push(raw);
        }
        Finished {
            member,
            raw_len,
            error,
        }
    });
}

fn new_member() -> Vec<u8> {
    let mut member = vec![0; C::MAX_COMPRESSED_BLOCK_SIZE];
    member[..C::BLOCK_LENGTH_OFFSET].copy_from_slice(&C::GZIP_BLOCK_PREAMBLE);
    member
}

// Equivalence: EQH-BGZF-POOL
/// Make the member of a block behind the preamble that `member` begins with. Return its size.
fn compress(encoder: &mut Encoder, raw: &[u8], member: &mut [u8]) -> io::Result<usize> {
    let payload =
        &mut member[C::BLOCK_HEADER_LENGTH..C::MAX_COMPRESSED_BLOCK_SIZE - C::BLOCK_FOOTER_LENGTH];
    let size = match encoder.encode(raw, payload)? {
        0 => {
            // A single final DEFLATE stored block always fits. Retain the
            // original boundary so pointers already handed out remain valid.
            let len = raw.len() as u16;
            payload[0] = 1;
            payload[1..3].copy_from_slice(&len.to_le_bytes());
            payload[3..5].copy_from_slice(&(!len).to_le_bytes());
            payload[5..5 + raw.len()].copy_from_slice(raw);
            5 + raw.len()
        }
        size => size,
    };
    let footer = C::BLOCK_HEADER_LENGTH + size;
    let total = footer + C::BLOCK_FOOTER_LENGTH;
    member[C::BLOCK_LENGTH_OFFSET..C::BLOCK_HEADER_LENGTH]
        .copy_from_slice(&((total - 1) as u16).to_le_bytes());
    member[footer..footer + 4].copy_from_slice(&crc32fast::hash(raw).to_le_bytes());
    member[footer + 4..total].copy_from_slice(&(raw.len() as u32).to_le_bytes());
    Ok(total)
}

// Equivalence: EQH-INDEX-MARKS
/// The addresses of the blocks since the last call of `count_marks`. The first entry
/// belongs to the block that was being filled at that time.
struct Marks {
    starts: Vec<i64>,
    /// Number of the block that belongs to the first entry.
    first: u64,
}

/// A BGZF writer. The destination and optional index can be owned or borrowed.
/// Use `&mut Vec<u8>` to retain in-memory output once the stream goes out of scope.
pub struct BlockCompressedOutputStream<'a> {
    output: Option<Box<dyn Write + 'a>>,
    file: Option<PathBuf>,
    indexer: Option<GZIIndexer<Box<dyn Write + 'a>>>,
    /// Not kept while the pool compresses.
    encoder: Option<Encoder>,
    configuration: Configuration,
    /// Blocks that the pool compresses, once it has taken over.
    ahead: Option<Ordered<Finished>>,
    /// A job panicked or a scoped encoder failed, so that a block is missing. Nothing may
    /// follow it.
    lost: bool,
    marks: Option<Marks>,
    raw: Vec<u8>,
    block: Vec<u8>,
    address: i64,
    /// Blocks before `address`.
    blocks: u64,
    // Retain partial writes until a complete block is on the destination.
    block_len: usize,
    written: usize,
    /// Size of the data in `block`.
    raw_len: usize,
    deferred_error: Option<io::Error>,
    closing: Option<bool>,
    pub(super) terminatorless: bool,
    /// Look for the terminator in `file` after closing.
    pub(in crate::htsjdk::samtools) verifies_terminator: bool,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message.into())
}

impl<'a> BlockCompressedOutputStream<'a> {
    /// Fail unless the SHA-256 digest of the file is `expected`, in lower case.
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
    /// default compression level of the fallback encoder.
    /// A zero-length result requests a stored block for an incompressible member.
    ///
    /// The threads of the pool call it as well. If it fails there, the error comes
    /// up to `2 * threads()` blocks later, and the stream takes no more data.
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
        let configuration = Configuration::new(level, factory)?;
        let encoder = configuration.encoder()?;
        Log::getInstance("BlockCompressedOutputStream").debug([if cfg!(feature = "libdeflate") {
            "Using deflater: LibdeflateDeflater"
        } else {
            "Using deflater: Deflater"
        }]);
        Ok(Self {
            output: Some(Box::new(output)),
            file: file.map(Path::to_path_buf),
            indexer: None,
            encoder: Some(encoder),
            configuration,
            ahead: None,
            lost: false,
            marks: None,
            raw: Vec::with_capacity(C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE),
            block: new_member(),
            address: 0,
            blocks: 0,
            block_len: 0,
            written: 0,
            raw_len: 0,
            deferred_error: None,
            closing: None,
            terminatorless: false,
            verifies_terminator: true,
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
    pub fn addIndexer64(&mut self, output: impl Write + 'a) -> io::Result<()> {
        self.attach_indexer(output, true)
    }

    fn attach_indexer(&mut self, output: impl Write + 'a, wide: bool) -> io::Result<()> {
        if self.block_number() != 0 {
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

    // Equivalence: EQH-BGZF-POOL
    /// This waits for the sizes of the blocks that the pool still compresses. A writer that
    /// needs a position for each record uses `mark`.
    pub fn getFilePointer(&self) -> i64 {
        let mut address = self.address;
        if let Some(ahead) = &self.ahead {
            ahead.visit(|block| address += block.member.len() as i64);
        }
        // Emission bounds the address to 48 bits and each raw block fits in 16.
        (address << 16) | self.raw.len() as i64
    }

    /// Number of the block that is being filled.
    pub(crate) fn block_number(&self) -> u64 {
        let ahead = self.ahead.as_ref().map_or(0, Ordered::len);
        self.blocks + ahead as u64 + u64::from(self.has_failed() && self.ahead.is_some())
    }

    /// Number of blocks in the destination.
    pub(crate) fn blocks_written(&self) -> u64 {
        self.blocks
    }

    /// Number of the block whose write has failed. It is the next one to be written.
    pub(crate) fn failed_block(&self) -> Option<u64> {
        self.has_failed().then_some(self.blocks)
    }

    fn has_failed(&self) -> bool {
        self.block_len != 0
    }

    // Equivalence: EQH-INDEX-MARKS
    /// Count the blocks from here on, for `mark`. Earlier marks lose their meaning.
    pub(crate) fn count_marks(&mut self) {
        let start = self.getFilePointer() >> 16;
        self.marks = Some(Marks {
            starts: vec![start],
            first: self.block_number(),
        });
    }

    // Equivalence: EQH-INDEX-MARKS
    /// The position in the stream, without waiting for the size of a block. The value is
    /// the file pointer, except that the address counts the blocks since `count_marks`.
    ///
    /// Two marks compare like their file pointers, and they are in the same block, in
    /// adjacent blocks or in none of both like these. An index builder that does nothing
    /// else with a pointer can therefore work with marks. In the end `resolve` replaces them.
    pub(crate) fn mark(&self) -> i64 {
        let Some(marks) = &self.marks else {
            return self.getFilePointer();
        };
        let number = (self.block_number() - marks.first) as i64;
        ((marks.starts[0] + number * MARK_STEP) << 16) | self.raw.len() as i64
    }

    // Equivalence: EQH-INDEX-MARKS
    /// Numbers of the blocks whose first byte was written after the mark `start`.
    pub(crate) fn blocks_begun(&self, start: i64) -> Range<u64> {
        let current = self.block_number();
        let ended = ((self.mark() >> 16) - (start >> 16)) / MARK_STEP;
        let first = current - ended as u64 + u64::from(start & 0xffff != 0);
        first..current + u64::from(!self.raw.is_empty())
    }

    // Equivalence: EQH-INDEX-MARKS
    /// The file pointer of a mark. A value from before `count_marks` stays as it is, and so
    /// does the -1 that index builders use.
    pub(crate) fn resolve(&self, mark: i64) -> i64 {
        let Some(marks) = &self.marks else {
            return mark;
        };
        let steps = (mark >> 16) - marks.starts[0];
        if steps <= 0 {
            return mark;
        }
        let number = (steps / MARK_STEP) as u64;
        let address = marks.starts.get(number as usize).copied();
        let address = address.unwrap_or_else(|| {
            let mut address = self.address;
            let mut missing = marks.first + number - self.blocks;
            if let Some(ahead) = &self.ahead {
                ahead.visit(|block| {
                    if missing != 0 {
                        address += block.member.len() as i64;
                        missing -= 1;
                    }
                });
            }
            address
        });
        (address << 16) | (mark & 0xffff)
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
        if self.closing.is_some() || self.output.is_none() || self.lost {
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

    fn send_block(&mut self) -> io::Result<()> {
        // HTSJDK writes one field after the other. A buffered file which is
        // abandoned can therefore end behind any of them.
        const HEADER: [usize; 12] = [1, 2, 3, 4, 8, 9, 10, 12, 13, 14, 16, 18];
        let writer = self.output.as_mut().ok_or_else(closed)?;
        let footer = self.block_len.saturating_sub(C::BLOCK_FOOTER_LENGTH);
        // The terminator is written in one piece.
        let fields = self.block[..self.block_len] != C::EMPTY_GZIP_BLOCK;
        while self.written < self.block_len {
            let end = HEADER
                .into_iter()
                .chain([footer, footer + 4])
                .find(|end| fields && *end > self.written)
                .unwrap_or(self.block_len);
            match writer.write(&self.block[self.written..end]) {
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

    /// Write the member in `block`. After a failure, the next call continues where it stopped.
    fn write_block(&mut self) -> io::Result<()> {
        let end = self.address + self.block_len as i64;
        Pointer::makeFilePointerAtStart(end).map_err(invalid)?;
        self.send_block()?;
        if let Some(indexer) = &mut self.indexer {
            indexer
                .addGzipBlock(self.address, self.raw_len as i64)
                .map_err(invalid)?;
        }
        self.address = end;
        self.blocks += 1;
        self.written = 0;
        self.block_len = 0;
        if let Some(marks) = self.marks.as_mut().filter(|m| m.first < self.blocks) {
            marks.starts.push(end);
        }
        Ok(())
    }

    // Equivalence: EQH-BGZF-POOL
    /// Finish the block that is being filled, if it contains anything.
    fn deflate_block(&mut self) -> io::Result<()> {
        if self.ahead.is_some() {
            self.write_ahead(false)?;
            if let Some(ahead) = self.ahead.as_mut().filter(|_| !self.raw.is_empty()) {
                submit(ahead, &self.raw, self.configuration);
                self.raw.clear();
            }
            return Ok(());
        }
        if self.raw.is_empty() {
            return Ok(());
        }
        if self.block_len == 0 {
            let encoder = match self.encoder.take() {
                Some(encoder) => encoder,
                None => self.configuration.encoder()?,
            };
            let encoder = self.encoder.insert(encoder);
            self.block_len = compress(encoder, &self.raw, &mut self.block)?;
            self.raw_len = self.raw.len();
        }
        self.write_block()?;
        self.raw.clear();
        if self.blocks == FIRST_BLOCKS && self.gains_from_pool() {
            self.ahead = Some(Ordered::new());
            self.encoder = None;
        }
        Ok(())
    }

    // Equivalence: EQH-BGZF-POOL
    fn gains_from_pool(&self) -> bool {
        // Level 0 only copies. Without a name, the destination may be in memory.
        threads() > 1
            && self.configuration.level != 0
            && self
                .file
                .as_deref()
                .and_then(|path| path.metadata().ok())
                .is_some_and(|m| m.is_file() || is_pipe(&m))
    }

    // Equivalence: EQH-BGZF-POOL
    /// Write the submitted blocks in order: all of them, or those that are ready and as many
    /// as it takes to make room for another one.
    fn write_ahead(&mut self, all: bool) -> io::Result<()> {
        if self.has_failed() {
            self.write_block()?;
        }
        let Some(mut ahead) = self.ahead.take() else {
            return Ok(());
        };
        let mut result = Ok(());
        while result.is_ok() && (all || ahead.is_full() || ahead.is_ready()) {
            self.lost = true;
            let block = ahead.take();
            self.lost = false;
            let Some(block) = block else { break };
            if let Some(error) = block.error {
                self.lost = true;
                result = Err(error);
                break;
            }
            self.block_len = block.member.len();
            self.block[..self.block_len].copy_from_slice(&block.member);
            self.raw_len = block.raw_len;
            result = self.write_block();
        }
        self.ahead = Some(ahead);
        result
    }

    // Equivalence: EQH-BGZF-POOL
    /// Write the submitted blocks. Return a failure that would have been reported by now if
    /// each block had been written when it was full. This is not the case for a block that no
    /// byte has followed: its failure stays for the next call. A failure is returned once.
    pub(crate) fn settle(&mut self) -> io::Result<()> {
        if self.ahead.is_none() {
            return Ok(());
        }
        let error = match self.deferred_error.take() {
            Some(error) => error,
            None if self.has_failed() => return Ok(()),
            None => match self.write_ahead(true) {
                Ok(()) => return Ok(()),
                Err(error) => error,
            },
        };
        if self.block_number() == self.blocks + 1 && self.raw.is_empty() {
            self.deferred_error = Some(error);
            return Ok(());
        }
        Err(error)
    }

    /// Force a partial block, changing the block boundaries of the output.
    pub fn flush(&mut self) -> io::Result<()> {
        self.check_open()?;
        self.deflate_block()?;
        self.write_ahead(true)?;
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
            self.block_len = 0;
        }
        self.output.take();
        if let Some(indexer) = &mut self.indexer {
            indexer.close()?;
        }
        if write_terminator && self.verifies_terminator {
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
        let path = path.display();
        let message = format!("Terminator block not found after closing BGZF file {path}");
        Err(io::Error::other(IOUtilError::new(
            "java.io.IOException",
            message,
        )))
    }
}

#[cfg(unix)]
pub(crate) fn is_pipe(metadata: &std::fs::Metadata) -> bool {
    std::os::unix::fs::FileTypeExt::is_fifo(&metadata.file_type())
}
#[cfg(not(unix))]
pub(crate) fn is_pipe(_: &std::fs::Metadata) -> bool {
    false
}

impl Drop for BlockCompressedOutputStream<'_> {
    fn drop(&mut self) {
        // After a failed write or a lost block nothing follows.
        if !self.has_failed() && !self.lost {
            // A second panic would end the process.
            let _ = catch_unwind(AssertUnwindSafe(|| self.write_ahead(true)));
        }
    }
}

impl LocationAware for BlockCompressedOutputStream<'_> {
    fn getPosition(&self) -> i64 {
        self.getFilePointer()
    }
    fn count_marks(&mut self) {
        Self::count_marks(self);
    }
    fn mark(&self) -> i64 {
        Self::mark(self)
    }
    fn resolve(&self, mark: i64) -> i64 {
        Self::resolve(self, mark)
    }
    fn settle(&mut self) -> io::Result<()> {
        Self::settle(self)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    /// A destination that keeps each `write` and fails from a given byte on.
    #[derive(Clone)]
    struct Calls(Rc<RefCell<Vec<Vec<u8>>>>, usize);

    impl Write for Calls {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut calls = self.0.borrow_mut();
            let free = self.1 - calls.iter().map(Vec::len).sum::<usize>();
            let n = bytes.len().min(free);
            if n == 0 {
                return Err(io::Error::other("full"));
            }
            calls.push(bytes[..n].to_vec());
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Write pieces of many sizes. Only a stream with a file name uses the pool.
    fn run(file: Option<&Path>, size: usize) -> (Vec<Vec<u8>>, Vec<i64>, bool) {
        let calls = Calls(Rc::default(), size);
        let mut stream = BlockCompressedOutputStream::new(calls.clone(), file).unwrap();
        stream.count_marks();
        let mut state = 1u32;
        let mut marks = Vec::new();
        let mut result = Ok(());
        for i in 0..6000 {
            marks.push(stream.mark());
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let piece: Vec<_> = (0..state >> 21).map(|j| ((j * i) >> 7) as u8).collect();
            result = stream.write_all(&piece);
            if i % 1000 == 999 {
                result = result.and_then(|()| stream.flush());
            }
            if i % 500 == 1 {
                assert_eq!(stream.resolve(stream.mark()), stream.getFilePointer());
            }
            if result.is_err() {
                break;
            }
        }
        assert_eq!(stream.ahead.is_some(), file.is_some() && threads() > 1);
        let result = result.and_then(|()| stream.close());
        let pointers = marks.iter().map(|m| stream.resolve(*m)).collect();
        drop(stream);
        let calls = calls.0.take();
        (calls, pointers, result.is_ok())
    }

    #[test]
    fn the_pool_does_not_change_what_is_written() {
        let path = std::env::temp_dir().join(format!("blocks-{}", std::process::id()));
        std::fs::write(&path, C::EMPTY_GZIP_BLOCK).unwrap();
        let (calls, pointers, ok) = run(None, usize::MAX);
        assert!(ok && calls.len() > 40);
        assert!(run(Some(&path), usize::MAX) == (calls.clone(), pointers, true));
        // Another decoder accepts each block with its checksum.
        let file = calls.concat();
        let mut decoder = flate2::read::MultiGzDecoder::new(&file[..]);
        assert!(io::copy(&mut decoder, &mut io::sink()).unwrap() > 1 << 20);
        let total: usize = calls.iter().map(Vec::len).sum();
        for size in [total / 2, total * 3 / 4 + 11, total - 1] {
            let (short, _, ok) = run(Some(&path), size);
            assert!(
                !ok && short == run(None, size).0,
                "failure after {size} bytes"
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(feature = "scoped-bgzf")]
    mod scoped {
        use super::*;

        /// Every member is one stored block, but only the odd ones come from here.
        fn stored(level: i32, raw: &[u8], out: &mut [u8]) -> io::Result<usize> {
            if raw.first() == Some(&b'!') {
                return Err(io::Error::other(format!("level {level}")));
            }
            if raw.len().is_multiple_of(2) {
                return Ok(0);
            }
            let size = raw.len() as u16;
            out[0] = 1;
            out[1..3].copy_from_slice(&size.to_le_bytes());
            out[3..5].copy_from_slice(&(!size).to_le_bytes());
            out[5..5 + raw.len()].copy_from_slice(raw);
            Ok(5 + raw.len())
        }
        fn too_long(_: i32, _: &[u8], out: &mut [u8]) -> io::Result<usize> {
            Ok(out.len() + 1)
        }

        #[test]
        fn the_pool_calls_the_encoder_of_the_stream() {
            let path = std::env::temp_dir().join(format!("scoped-{}", std::process::id()));
            std::fs::write(&path, C::EMPTY_GZIP_BLOCK).unwrap();
            let standard = run(None, usize::MAX);
            let runs = BlockCompressedOutputStream::withScopedBgzfEncoder(stored, || {
                [None, Some(path.as_path())].map(|file| run(file, usize::MAX))
            });
            assert!(runs[0] == runs[1] && runs[0].2);
            assert!(runs[0].0.concat().len() > standard.0.concat().len());
            let file = runs[0].0.concat();
            let decode = |file: &[u8]| {
                let mut data = Vec::new();
                flate2::read::MultiGzDecoder::new(file)
                    .read_to_end(&mut data)
                    .unwrap();
                data
            };
            assert!(decode(&file) == decode(&standard.0.concat()));
            assert!(run(None, usize::MAX) == standard);
            std::fs::remove_file(path).unwrap();
        }

        #[test]
        fn nothing_follows_a_block_that_the_encoder_refuses() {
            let path = std::env::temp_dir().join(format!("refused-{}", std::process::id()));
            std::fs::write(&path, C::EMPTY_GZIP_BLOCK).unwrap();
            let size = C::DEFAULT_UNCOMPRESSED_BLOCK_SIZE;
            for file in [None, Some(path.as_path())] {
                let calls = Calls(Rc::default(), usize::MAX);
                let mut stream = BlockCompressedOutputStream::withScopedBgzfEncoder(stored, || {
                    BlockCompressedOutputStream::withCompressionLevel(calls.clone(), file, -1)
                })
                .unwrap();
                // Closed outside of the scope
                for block in 0..40 {
                    let byte = if block == 20 { b'!' } else { b'a' };
                    if stream.write(&vec![byte; size]).is_err() {
                        break;
                    }
                }
                assert!(stream.close().is_err());
                drop(stream);
                let written = calls.0.take().concat();
                assert_eq!(written.len(), 20 * (size + 5 + 26));
            }
            std::fs::remove_file(path).unwrap();
        }

        #[test]
        fn scopes_nest_and_end_with_a_panic() {
            let current = || BlockCompressedOutputStream::scopedBgzfEncoder().map(|f| f as usize);
            BlockCompressedOutputStream::withScopedBgzfEncoder(stored, || {
                let outer = current();
                let _ = catch_unwind(|| {
                    BlockCompressedOutputStream::withScopedBgzfEncoder(too_long, || {
                        assert_ne!(current(), outer);
                        let mut stream =
                            BlockCompressedOutputStream::new(io::sink(), None).unwrap();
                        stream.write(b"abc").unwrap();
                        let error = stream.close().unwrap_err();
                        assert_eq!(error.to_string(), "Invalid BGZF payload length");
                        panic!("leave the scope");
                    })
                });
                assert_eq!(current(), outer);
            });
            assert_eq!(current(), None);
        }

        #[test]
        fn the_digest_of_a_library_is_compared() {
            let path = std::env::temp_dir().join(format!("library-{}", std::process::id()));
            std::fs::write(&path, "abc").unwrap();
            let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
            BlockCompressedOutputStream::checkEncoderLibrary(&path, digest).unwrap();
            assert!(BlockCompressedOutputStream::checkEncoderLibrary(&path, "").is_err());
            std::fs::remove_file(path).unwrap();
        }
    }
}
