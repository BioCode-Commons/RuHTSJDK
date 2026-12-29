//! Xerial Snappy streams used for HTSJDK temporary data. Each chunk contains
//! a raw Snappy block and a big-endian compressed length. These files have a
//! 16-byte Xerial header, distinct from the standard Snappy framed format.
//! Compressed bytes can vary by encoder even for identical block boundaries.
#![allow(non_snake_case)]

#[cfg(feature = "snappy")]
use super::parallelism::{threads, Ordered};
use super::Log;
use std::io::{self, BufRead, Read, Write};

const HEADER: [u8; 16] = *b"\x82SNAPPY\0\0\0\0\x01\0\0\0\x01";
const BLOCK: usize = 32768;
const MAX_CHUNK: i32 = 536870912;

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Stream is closed")
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
#[cfg(not(feature = "snappy"))]
fn unavailable() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "Snappy support is disabled")
}

/// Only this adapter imports the optional compression implementation.
pub struct SnappyLoaderInternal;
impl SnappyLoaderInternal {
    pub fn tryToLoadSnappy() -> bool {
        let Ok(mut writer) = SnappyOutputStream::new(Vec::with_capacity(1000)) else {
            return false;
        };
        let available = writer.write_all(b"Hello World!").is_ok() && writer.close().is_ok();
        if available {
            Log::getInstance("SnappyLoaderInternal").debug(["Snappy successfully loaded."]);
        }
        available
    }
    pub fn getInputStreamWrapper<R: Read>() -> fn(R) -> io::Result<SnappyInputStream<R>> {
        SnappyInputStream::new
    }
    pub fn getOutputStreamWrapper<W: Write>() -> fn(W) -> io::Result<SnappyOutputStream<W>> {
        SnappyOutputStream::new
    }
}

/// Blocks at the start of a stream that the calling thread compresses itself.
#[cfg(feature = "snappy")]
const FIRST_BLOCKS: usize = 8;
/// Blocks for one job of the pool, about a quarter of a millisecond.
#[cfg(feature = "snappy")]
const BLOCKS: usize = 4;

/// The most that the chunk of one block can take in the stream.
#[cfg(feature = "snappy")]
fn chunk_limit(raw: usize) -> usize {
    4 + snap::raw::max_compress_len(raw)
}

/// Append the chunk of a block.
#[cfg(feature = "snappy")]
fn compress(encoder: &mut snap::raw::Encoder, raw: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
    let start = out.len();
    out.resize(start + chunk_limit(raw.len()), 0);
    let used = encoder
        .compress(raw, &mut out[start + 4..])
        .map_err(io::Error::other)?;
    out[start..start + 4].copy_from_slice(&(used as i32).to_be_bytes());
    out.truncate(start + 4 + used);
    Ok(())
}

// Equivalence: EQH-SPILL-POOL
/// Some blocks and, after `compress`, their chunks and where each of them ends.
#[cfg(feature = "snappy")]
#[derive(Default)]
struct Blocks {
    raw: Vec<u8>,
    encoded: Vec<u8>,
    ends: Vec<usize>,
}
#[cfg(feature = "snappy")]
impl Blocks {
    fn compress(&mut self) -> io::Result<()> {
        thread_local! {
            static ENCODER: std::cell::RefCell<snap::raw::Encoder> =
                std::cell::RefCell::new(snap::raw::Encoder::new());
        }
        self.encoded.clear();
        self.ends.clear();
        ENCODER.with_borrow_mut(|encoder| {
            for raw in self.raw.chunks(BLOCK) {
                compress(encoder, raw, &mut self.encoded)?;
                self.ends.push(self.encoded.len());
            }
            Ok(())
        })
    }
}

/// Compatible with Xerial SnappyOutputStream using HTSJDK's fixed block size.
/// Close explicitly to propagate delayed I/O failures. Dropping is best effort.
///
/// After `use_pool`, the pool of [`super::parallelism`] compresses the blocks of a long stream.
/// The destination receives the same `write` calls: the blocks are cut at the same places, a
/// chunk depends on the data of its block only, and the calling thread passes the chunks on in
/// order, collected by the same rule. The failure of a write is noticed later. The stream is
/// closed then.
pub struct SnappyOutputStream<W: Write> {
    output: Option<W>,
    block: Vec<u8>,
    encoded: Vec<u8>,
    header_written: bool,
    #[cfg(feature = "snappy")]
    encoder: Box<snap::raw::Encoder>,
    /// Blocks before the pool takes over, if it is wanted.
    #[cfg(feature = "snappy")]
    until_pool: Option<usize>,
    #[cfg(feature = "snappy")]
    ahead: Option<Ordered<io::Result<Blocks>>>,
    #[cfg(feature = "snappy")]
    spare: Vec<Blocks>,
    /// Belongs to an earlier write.
    late_failure: Option<io::Error>,
}

impl<W: Write> SnappyOutputStream<W> {
    #[cfg(not(feature = "snappy"))]
    fn new(_: W) -> io::Result<Self> {
        Err(unavailable())
    }
    #[cfg(feature = "snappy")]
    fn new(output: W) -> io::Result<Self> {
        Ok(Self {
            output: Some(output),
            block: Vec::with_capacity(BLOCK),
            encoded: Vec::with_capacity(HEADER.len() + 4 + snap::raw::max_compress_len(BLOCK)),
            header_written: false,
            encoder: Box::new(snap::raw::Encoder::new()),
            until_pool: None,
            ahead: None,
            spare: Vec::new(),
            late_failure: None,
        })
    }
    // Equivalence: EQH-SPILL-POOL
    pub(super) fn use_pool(&mut self) {
        #[cfg(feature = "snappy")]
        if threads() > 1 && self.ahead.is_none() {
            self.until_pool = Some(FIRST_BLOCKS);
        }
    }
    /// How much data `block` collects.
    fn block_size(&self) -> usize {
        #[cfg(feature = "snappy")]
        if self.ahead.is_some() {
            return BLOCKS * BLOCK;
        }
        BLOCK
    }
    pub fn get_ref(&self) -> Option<&W> {
        self.output.as_ref()
    }
    fn dump(&mut self) -> io::Result<()> {
        if !self.encoded.is_empty() {
            self.output
                .as_mut()
                .ok_or_else(closed)?
                .write_all(&self.encoded)?;
            self.encoded.clear();
        }
        Ok(())
    }
    fn compress(&mut self) -> io::Result<()> {
        if !self.header_written {
            self.encoded.extend(HEADER);
            self.header_written = true;
        }
        if self.block.is_empty() {
            return Ok(());
        }
        #[cfg(not(feature = "snappy"))]
        {
            Err(unavailable())
        }
        #[cfg(feature = "snappy")]
        {
            if self.ahead.is_some() {
                self.take_chunks(false)?;
                self.submit();
                return Ok(());
            }
            self.make_room(self.block.len())?;
            compress(&mut self.encoder, &self.block, &mut self.encoded)?;
            self.block.clear();
            if let Some(blocks) = self.until_pool.take() {
                if blocks == 1 {
                    self.ahead = Some(Ordered::new());
                } else {
                    self.until_pool = Some(blocks - 1);
                }
            }
            Ok(())
        }
    }
    /// Write the collected chunks if the next one might not fit behind them.
    #[cfg(feature = "snappy")]
    fn make_room(&mut self, raw: usize) -> io::Result<()> {
        // Xerial uses a strict less-than comparison. A first block of
        // exactly 32768 bytes therefore flushes just the header first.
        if self.encoded.len() + chunk_limit(raw) >= HEADER.len() + chunk_limit(BLOCK) {
            self.dump()?;
        }
        Ok(())
    }
    #[cfg(feature = "snappy")]
    fn submit(&mut self) {
        let Some(ahead) = &mut self.ahead else { return };
        let mut blocks = self.spare.pop().unwrap_or_default();
        // Keep the buffer of this thread, as in BlockCompressedOutputStream.
        blocks.raw.clear();
        blocks.raw.extend_from_slice(&self.block);
        self.block.clear();
        ahead.submit(move || blocks.compress().map(|()| blocks));
    }
    // Equivalence: EQH-SPILL-POOL
    /// Collect the chunks of the pool in order: all of them, or those that are ready and as
    /// many as it takes to make room for another job.
    #[cfg(feature = "snappy")]
    fn take_chunks(&mut self, all: bool) -> io::Result<()> {
        let Some(mut ahead) = self.ahead.take() else {
            return Ok(());
        };
        while all || ahead.is_full() || ahead.is_ready() {
            let Some(blocks) = ahead.take() else { break };
            let result = blocks.and_then(|blocks| {
                let mut start = 0;
                for (raw, &end) in blocks.raw.chunks(BLOCK).zip(&blocks.ends) {
                    self.make_room(raw.len())?;
                    self.encoded.extend_from_slice(&blocks.encoded[start..end]);
                    start = end;
                }
                self.spare.push(blocks);
                Ok(())
            });
            if result.is_err() {
                // The rest of the data is lost.
                self.output = None;
                return result;
            }
        }
        self.ahead = Some(ahead);
        Ok(())
    }
    // Equivalence: EQH-SPILL-POOL
    /// Report the failure of an earlier write that has not been noticed yet.
    pub(super) fn settle(&mut self) -> io::Result<()> {
        #[cfg(feature = "snappy")]
        self.take_chunks(true)?;
        Ok(())
    }
    /// Let the next `write` fail with this error of an earlier one.
    pub(super) fn fail_next(&mut self, error: io::Error) {
        self.late_failure = Some(error);
    }
    // Equivalence: EQH-SPILL-POOL
    /// Go on without the pool, in the state that the stream would have without it. The next
    /// `write` reports a failure. A codec can thus give it the message that it gives to all of
    /// its writes, as long as it still has something to write.
    pub(super) fn leave_pool(&mut self) {
        #[cfg(feature = "snappy")]
        if self.ahead.is_some() {
            let mut result = self.take_chunks(true);
            self.ahead = None;
            let data = std::mem::take(&mut self.block);
            for raw in data.chunks(BLOCK) {
                self.block.extend_from_slice(raw);
                if raw.len() == BLOCK {
                    result = result.and_then(|()| self.compress());
                }
            }
            self.late_failure = result.err();
        }
    }
    /// Java's write(int) compresses a full buffer on the next call, whereas
    /// the byte-array overload compresses as soon as the buffer fills.
    pub fn writeByte(&mut self, value: i32) -> io::Result<()> {
        if self.output.is_none() {
            return Err(closed());
        }
        if self.block.len() == self.block_size() {
            self.compress()?;
        }
        self.block.push(value as u8);
        Ok(())
    }
    pub fn close(&mut self) -> io::Result<()> {
        if self.output.is_none() {
            return Ok(());
        }
        let result = self.flush();
        self.output = None;
        result
    }
    pub fn finish(mut self) -> io::Result<W> {
        let result = self.flush();
        let inner = self.output.take().ok_or_else(closed)?;
        result?;
        Ok(inner)
    }
}
impl<W: Write> Write for SnappyOutputStream<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(error) = self.late_failure.take() {
            self.output = None;
            return Err(error);
        }
        if self.output.is_none() {
            return Err(closed());
        }
        let mut data = bytes;
        while !data.is_empty() {
            let n = data.len().min(self.block_size() - self.block.len());
            self.block.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.block.len() == self.block_size() {
                self.compress()?;
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some(error) = self.late_failure.take() {
            self.output = None;
            return Err(error);
        }
        if self.output.is_none() {
            return Err(closed());
        }
        self.compress()?;
        self.settle()?;
        self.dump()?;
        self.output.as_mut().ok_or_else(closed)?.flush()
    }
}
impl<W: Write> Drop for SnappyOutputStream<W> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn read_up_to(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<usize> {
    let mut pos = 0;
    while pos < bytes.len() {
        match input.read(&mut bytes[pos..]) {
            Ok(0) => break,
            Ok(n) => pos += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(pos)
}

fn grouped(n: i32) -> String {
    let digits = n.to_string();
    let mut output = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            output.push(',');
        }
        output.push(digit);
    }
    output
}

/// A stream of Xerial chunks, or a single unframed Snappy block when the
/// initial bytes do not contain a complete Xerial header.
pub struct SnappyInputStream<R: Read> {
    input: Option<R>,
    compressed: Vec<u8>,
    decoded: Vec<u8>,
    position: usize,
    finished: bool,
}
impl<R: Read> SnappyInputStream<R> {
    #[cfg(not(feature = "snappy"))]
    fn new(_: R) -> io::Result<Self> {
        Err(unavailable())
    }
    #[cfg(feature = "snappy")]
    fn new(mut input: R) -> io::Result<Self> {
        let mut header = [0; 16];
        let n = read_up_to(&mut input, &mut header)?;
        if n == 0 {
            return Err(invalid("[EMPTY_INPUT] Cannot decompress empty stream"));
        }
        // The initial header is recognized by magic alone. Version checks
        // are only applied to headers between concatenated streams.
        let raw = n < header.len() || header[..8] != HEADER[..8];
        let mut stream = Self {
            input: Some(input),
            compressed: Vec::new(),
            decoded: Vec::new(),
            position: 0,
            finished: raw,
        };
        if raw {
            stream.compressed.extend_from_slice(&header[..n]);
            stream
                .input
                .as_mut()
                .unwrap()
                .read_to_end(&mut stream.compressed)?;
            stream.decode()?;
        }
        Ok(stream)
    }
    #[cfg(not(feature = "snappy"))]
    fn decode(&mut self) -> io::Result<()> {
        Err(unavailable())
    }
    #[cfg(feature = "snappy")]
    fn decode(&mut self) -> io::Result<()> {
        let n =
            snap::raw::decompress_len(&self.compressed).map_err(|_| invalid("PARSING_ERROR(2)"))?;
        // A copy command emits at most 64 bytes. Reject impossible claims
        // before allocating based on the advertised uncompressed size.
        if n > i32::MAX as usize || n > self.compressed.len().saturating_mul(64) {
            return Err(invalid("FAILED_TO_UNCOMPRESS(5)"));
        }
        self.decoded.clear();
        self.position = 0;
        self.decoded.try_reserve(n).map_err(io::Error::other)?;
        self.decoded.resize(n, 0);
        if snap::raw::Decoder::new()
            .decompress(&self.compressed, &mut self.decoded)
            .is_err()
        {
            self.decoded.clear();
            return Err(invalid("FAILED_TO_UNCOMPRESS(5)"));
        }
        self.position = 0;
        Ok(())
    }
    fn next_chunk(&mut self) -> io::Result<bool> {
        let input = self.input.as_mut().ok_or_else(closed)?;
        while !self.finished {
            let mut header = [0; 16];
            if read_up_to(input, &mut header[..4])? < 4 {
                self.finished = true;
                break;
            }
            if header[..4] == HEADER[..4] {
                if read_up_to(input, &mut header[4..])? < 12 {
                    self.finished = true;
                    return Err(invalid(
                        "[FAILED_TO_UNCOMPRESS] Insufficient header size in a concatenated block",
                    ));
                }
                if header[..8] != HEADER[..8] {
                    return Ok(false);
                }
                let version = i32::from_be_bytes(header[8..12].try_into().unwrap());
                if version < 1 {
                    return Err(invalid(format!("[INCOMPATIBLE_VERSION] Compressed with an incompatible codec version {version}. At least version 1 is required")));
                }
                continue;
            }
            let size = i32::from_be_bytes(header[..4].try_into().unwrap());
            if size < 0 {
                return Err(invalid(format!(
                    "[INVALID_CHUNK_SIZE] chunkSize is too big or negative : {size}"
                )));
            }
            if size > MAX_CHUNK {
                return Err(invalid(format!("[FAILED_TO_UNCOMPRESS] Received chunkSize {} is greater than max configured chunk size {}",grouped(size),grouped(MAX_CHUNK))));
            }
            // Grow only as bytes arrive, so a truncated chunk never allocates
            // the advertised (potentially very large) length all at once.
            self.compressed.clear();
            input
                .by_ref()
                .take(size as u64)
                .read_to_end(&mut self.compressed)?;
            if self.compressed.len() != size as usize {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "failed to read chunk",
                ));
            }
            self.decode()?;
            return Ok(true);
        }
        Ok(false)
    }
    pub fn get_ref(&self) -> Option<&R> {
        self.input.as_ref()
    }
    pub fn available(&mut self) -> io::Result<i32> {
        if self.position == self.decoded.len() && !self.next_chunk()? {
            return Ok(0);
        }
        Ok((self.decoded.len() - self.position) as i32)
    }
    pub fn readByte(&mut self) -> io::Result<i32> {
        let mut one = [0];
        Ok(if self.read(&mut one)? == 0 {
            -1
        } else {
            i32::from(one[0])
        })
    }
    pub fn close(&mut self) {
        self.input = None;
        self.decoded = Vec::new();
        self.compressed = Vec::new();
        self.position = 0;
    }
}
impl<R: Read> BufRead for SnappyInputStream<R> {
    /// The rest of the current chunk, or the next one. An error does not lose earlier data.
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while self.position == self.decoded.len() {
            if !self.next_chunk()? {
                break;
            }
        }
        Ok(&self.decoded[self.position..])
    }
    fn consume(&mut self, n: usize) {
        self.position += n;
    }
}
impl<R: Read> Read for SnappyInputStream<R> {
    fn read(&mut self, mut bytes: &mut [u8]) -> io::Result<usize> {
        let mut count = 0;
        while !bytes.is_empty() {
            if self.position == self.decoded.len() {
                if !self.next_chunk()? {
                    break;
                }
                continue;
            }
            let n = bytes.len().min(self.decoded.len() - self.position);
            bytes[..n].copy_from_slice(&self.decoded[self.position..self.position + n]);
            self.position += n;
            bytes = &mut bytes[n..];
            count += n;
        }
        Ok(count)
    }
}
