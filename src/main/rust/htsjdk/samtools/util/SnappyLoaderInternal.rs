//! Xerial Snappy streams used for HTSJDK temporary data. Each chunk contains
//! a raw Snappy block and a big-endian compressed length. These files have a
//! 16-byte Xerial header, distinct from the standard Snappy framed format.
//! Compressed bytes can vary by encoder even for identical block boundaries.
#![allow(non_snake_case)]

use std::io::{self, Read, Write};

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
    pub(crate) fn tryToLoadSnappy() -> bool {
        let Ok(mut writer) = SnappyOutputStream::new(Vec::with_capacity(1000)) else {
            return false;
        };
        writer.write_all(b"Hello World!").is_ok() && writer.close().is_ok()
    }
    pub(crate) fn getInputStreamWrapper<R: Read>() -> fn(R) -> io::Result<SnappyInputStream<R>> {
        SnappyInputStream::new
    }
    pub(crate) fn getOutputStreamWrapper<W: Write>() -> fn(W) -> io::Result<SnappyOutputStream<W>> {
        SnappyOutputStream::new
    }
}

/// Compatible with Xerial SnappyOutputStream using HTSJDK's fixed block size.
/// Close explicitly to propagate delayed I/O failures. Dropping is best effort.
pub struct SnappyOutputStream<W: Write> {
    output: Option<W>,
    block: Vec<u8>,
    encoded: Vec<u8>,
    header_written: bool,
    #[cfg(feature = "snappy")]
    encoder: Box<snap::raw::Encoder>,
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
        })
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
            let maximum = snap::raw::max_compress_len(self.block.len());
            let capacity = HEADER.len() + 4 + snap::raw::max_compress_len(BLOCK);
            // Xerial uses a strict less-than comparison. A first block of
            // exactly 32768 bytes therefore flushes just the header first.
            if self.encoded.len() + 4 + maximum >= capacity {
                self.dump()?;
            }
            let start = self.encoded.len();
            self.encoded.resize(start + 4 + maximum, 0);
            let used = self
                .encoder
                .compress(&self.block, &mut self.encoded[start + 4..])
                .map_err(io::Error::other)?;
            self.encoded[start..start + 4].copy_from_slice(&(used as i32).to_be_bytes());
            self.encoded.truncate(start + 4 + used);
            self.block.clear();
            Ok(())
        }
    }
    /// Java's write(int) compresses a full buffer on the next call, whereas
    /// the byte-array overload compresses as soon as the buffer fills.
    pub fn writeByte(&mut self, value: i32) -> io::Result<()> {
        if self.output.is_none() {
            return Err(closed());
        }
        if self.block.len() == BLOCK {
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
        if self.output.is_none() {
            return Err(closed());
        }
        let mut data = bytes;
        while !data.is_empty() {
            let n = data.len().min(BLOCK - self.block.len());
            self.block.extend_from_slice(&data[..n]);
            data = &data[n..];
            if self.block.len() == BLOCK {
                self.compress()?;
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.output.is_none() {
            return Err(closed());
        }
        self.compress()?;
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
