//! CRAM 3.1 uint7 fields, packed symbol tables and stripe transposition.
//! A slice represents a ByteBuffer's active region. Indexed packing starts
//! at index zero, while relative reads and writes consume their slices.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::{cram::thrown, util::heap_limit};
use std::borrow::Cow;
use std::io::{self, ErrorKind, Write};

#[derive(Clone, Copy, Debug, Default)]
pub struct CompressionUtils;

fn bounds(index: i32, len: usize) -> io::Error {
    thrown::array_index(
        ErrorKind::InvalidInput,
        format!("Index {index} out of bounds for length {len}"),
    )
}

fn overflow(e: io::Error) -> io::Error {
    if e.kind() == ErrorKind::WriteZero {
        thrown::overflow(ErrorKind::WriteZero)
    } else {
        e
    }
}
fn width(count: i32) -> usize {
    match count {
        ..=1 => 0,
        2 => 1,
        3..=4 => 2,
        _ => 4,
    }
}
fn encoded(value: i32) -> ([u8; 5], usize) {
    // Java's arithmetic shift emits one low seven-bit group for negative inputs.
    let mut bytes = [0; 5];
    let mut shift = 0;
    while value >> shift > 127 {
        shift += 7;
    }
    let mut n = 0;
    loop {
        bytes[n] = ((value >> shift) & 127) as u8 | if shift == 0 { 0 } else { 128 };
        n += 1;
        if shift == 0 {
            return (bytes, n);
        }
        shift -= 7;
    }
}
impl CompressionUtils {
    pub const fn new() -> Self {
        Self
    }
    /// The destination can be a growing vector or a remaining writable slice.
    pub fn writeUint7(value: i32, out: &mut (impl Write + ?Sized)) -> io::Result<()> {
        let (bytes, n) = encoded(value);
        out.write_all(&bytes[..n]).map_err(overflow)
    }
    pub fn readUint7(input: &mut &[u8]) -> io::Result<i32> {
        let mut value = 0i32;
        loop {
            let (&byte, rest) = input
                .split_first()
                .ok_or_else(|| thrown::underflow(ErrorKind::UnexpectedEof))?;
            *input = rest;
            value = (value << 7) | i32::from(byte & 127);
            if byte < 128 {
                return Ok(value);
            }
        }
    }
    /// The byte-array overload commits the write position only on success.
    pub fn writeUint7Bytes(value: i32, buf: &mut [u8], pos: &mut i32) -> io::Result<()> {
        let (bytes, n) = encoded(value);
        let mut p = *pos;
        let len = buf.len();
        for &byte in &bytes[..n] {
            *buf.get_mut(p as usize).ok_or_else(|| bounds(p, len))? = byte;
            p = p.wrapping_add(1);
        }
        *pos = p;
        Ok(())
    }
    /// The byte-array overload increments the position even on a failed get.
    pub fn readUint7Bytes(buf: &[u8], pos: &mut i32) -> io::Result<i32> {
        let mut value = 0i32;
        loop {
            let p = *pos;
            *pos = p.wrapping_add(1);
            let byte = *buf.get(p as usize).ok_or_else(|| bounds(p, buf.len()))?;
            value = (value << 7) | i32::from(byte & 127);
            if byte < 128 {
                return Ok(value);
            }
        }
    }

    /// Emit the mapping header separately from the low-bit-first packed data.
    pub fn encodePack(
        input: &[u8],
        out: &mut (impl Write + ?Sized),
        frequencies: &[i32],
        mapping: &[i32],
        num_symbols: i32,
    ) -> io::Result<Vec<u8>> {
        let bits = width(num_symbols);
        let mut packed = Vec::new();
        if let Some(group) = 8usize.checked_div(bits) {
            packed.reserve(input.len().div_ceil(group));
            for bytes in input.chunks(group) {
                let mut byte = 0u8;
                for (i, &symbol) in bytes.iter().enumerate() {
                    let mapped = *mapping
                        .get(symbol as usize)
                        .ok_or_else(|| bounds(i32::from(symbol), mapping.len()))?;
                    byte = byte.wrapping_add((mapped << (i * bits)) as u8);
                }
                packed.push(byte);
            }
        }
        out.write_all(&[num_symbols as u8]).map_err(overflow)?;
        for i in 0..256 {
            if *frequencies
                .get(i)
                .ok_or_else(|| bounds(i as i32, frequencies.len()))?
                > 0
            {
                out.write_all(&[i as u8]).map_err(overflow)?;
            }
        }
        Self::writeUint7(packed.len() as i32, out)?;
        Ok(packed)
    }

    pub fn decodePack(
        input: &[u8],
        mapping: &[u8],
        num_symbols: i32,
        output_len: i32,
    ) -> io::Result<Vec<u8>> {
        let mut out = Self::allocateByteBuffer(output_len)?;
        // The utility itself leaves the output zero-filled for >16 symbols.
        // Higher-level codecs reject this count when reading the header.
        if num_symbols > 16 {
            return Ok(out);
        }
        let bits = width(num_symbols);
        let mask = (1usize << bits) - 1;
        for (i, byte) in out.iter_mut().enumerate() {
            let index = if bits == 0 {
                0
            } else {
                let pos = i * bits / 8;
                let packed = *input
                    .get(pos)
                    .ok_or_else(|| thrown::index(ErrorKind::InvalidInput))?;
                (usize::from(packed) >> (i * bits % 8)) & mask
            };
            *byte = *mapping
                .get(index)
                .ok_or_else(|| bounds(index as i32, mapping.len()))?;
        }
        Ok(out)
    }

    pub fn allocateOutputBuffer(input_size: i32) -> io::Result<Vec<u8>> {
        Self::allocateByteBuffer(input_size.wrapping_add(257 * 257 * 3 + 9))
    }
    /// Byte arrays use explicit little-endian conversions at multi-byte accesses.
    pub fn allocateByteBuffer(size: i32) -> io::Result<Vec<u8>> {
        if size < 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                format!("capacity < 0: ({size} < 0)"),
            ));
        }
        heap_limit::check(size as usize)?;
        let mut data = Vec::new();
        data.try_reserve_exact(size as usize)
            .map_err(|e| io::Error::new(ErrorKind::OutOfMemory, e))?;
        data.resize(size as usize, 0);
        Ok(data)
    }
    pub fn wrap(bytes: &mut [u8]) -> &mut [u8] {
        bytes
    }
    pub fn slice(remaining: &mut [u8]) -> &mut [u8] {
        remaining
    }

    pub const fn getStripeNumStreams() -> i32 {
        4
    }
    pub fn buildStripeUncompressedSizes(total: i32) -> [i32; 4] {
        std::array::from_fn(|i| total / 4 + i32::from((i as i32) < total % 4))
    }
    pub fn stripeTranspose(input: &[u8], sizes: &[i32]) -> io::Result<Vec<Vec<u8>>> {
        let mut chunks = Vec::with_capacity(sizes.len());
        for (lane, &size) in sizes.iter().enumerate() {
            let mut chunk = Self::allocateByteBuffer(size)?;
            for (i, b) in chunk.iter_mut().enumerate() {
                let index = i * sizes.len() + lane;
                *b = *input
                    .get(index)
                    .ok_or_else(|| thrown::index(ErrorKind::InvalidInput))?;
            }
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    /// The full backing array is returned directly, regardless of position.
    pub fn toByteArray(buffer: &[u8]) -> &[u8] {
        buffer
    }
    /// Heap buffer view with explicit Java array offset, position and limit.
    /// Reproduce the original copy length, including its subtraction of the
    /// array offset. A successful copy advances the relative position.
    pub fn toByteArrayRange<'a>(
        backing: &'a [u8],
        offset: i32,
        position: &mut i32,
        limit: i32,
    ) -> io::Result<Cow<'a, [u8]>> {
        if offset < 0
            || *position < 0
            || *position > limit
            || offset as usize + limit as usize > backing.len()
        {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Invalid buffer range",
            ));
        }
        if offset == 0 && limit as usize == backing.len() {
            return Ok(Cow::Borrowed(backing));
        }
        let len = limit - offset;
        if len < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                len.to_string(),
            ));
        }
        if len > limit - *position {
            return Err(thrown::underflow(ErrorKind::UnexpectedEof));
        }
        let start = offset as usize + *position as usize;
        *position += len;
        Ok(Cow::Owned(backing[start..start + len as usize].to_vec()))
    }
}
