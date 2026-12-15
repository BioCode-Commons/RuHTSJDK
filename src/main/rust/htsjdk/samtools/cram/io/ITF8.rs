//! HTSJDK 5.0.0 variable-length encoding of all 32 bits of a Java int.
#![allow(non_snake_case)]
use super::{input_stream_utils::next_buffer, CramInput};
use std::io::{self, ErrorKind, Write};

#[derive(Default, Debug)]
pub struct ITF8;
impl ITF8 {
    pub const MAX_BYTES: i32 = 5;
    pub const MAX_BITS: i32 = 8 * Self::MAX_BYTES;
    pub const fn new() -> Self {
        Self
    }

    fn decode(mut next: impl FnMut() -> io::Result<i32>) -> io::Result<i32> {
        let first = next()?;
        if first < 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        if first >= 0xf0 {
            return Ok(((first & 15) << 28)
                | (next()? << 20)
                | (next()? << 12)
                | (next()? << 4)
                | (next()? & 15));
        }
        let extra = (first as u8).leading_ones();
        let mut value = first & (0x7f >> extra);
        for _ in 0..extra {
            value = (value << 8) | next()?;
        }
        Ok(value)
    }

    /// InputStream and CRAMByteReader overloads. Only a missing initial
    /// byte raises EOF. Later -1 values participate in the bit operations.
    pub fn readUnsignedITF8(input: &mut (impl CramInput + ?Sized)) -> io::Result<i32> {
        Self::decode(|| input.read_byte())
    }

    /// ByteBuffer overload. Each successful get advances the input slice.
    pub fn readUnsignedITF8Buffer(buffer: &mut &[u8]) -> io::Result<i32> {
        Self::decode(|| next_buffer(buffer))
    }

    /// byte[] overload. A truncated array gives a buffer underflow.
    pub fn readUnsignedITF8Bytes(mut bytes: &[u8]) -> io::Result<i32> {
        Self::readUnsignedITF8Buffer(&mut bytes)
    }

    fn encode(value: i32) -> ([u8; 5], usize) {
        let x = value as u32;
        let [a, b, c, d] = x.to_be_bytes();
        if x < 1 << 7 {
            ([d, 0, 0, 0, 0], 1)
        } else if x < 1 << 14 {
            ([0x80 | c, d, 0, 0, 0], 2)
        } else if x < 1 << 21 {
            ([0xc0 | b, c, d, 0, 0], 3)
        } else if x < 1 << 28 {
            ([0xe0 | a, b, c, d, 0], 4)
        } else {
            // HTSJDK writes the entire low byte in the last slot, even
            // though the reader only needs its low four bits.
            (
                [
                    0xf0 | (a >> 4),
                    (x >> 20) as u8,
                    (x >> 12) as u8,
                    (x >> 4) as u8,
                    d,
                ],
                5,
            )
        }
    }

    /// OutputStream and CRAMByteWriter overloads. Returns the number of bits.
    pub fn writeUnsignedITF8(value: i32, output: &mut (impl Write + ?Sized)) -> io::Result<i32> {
        let (data, n) = Self::encode(value);
        for &byte in &data[..n] {
            output.write_all(&[byte])?;
        }
        Ok(n as i32 * 8)
    }

    /// ByteBuffer overload. On overflow, all bytes that fit remain written.
    pub fn writeUnsignedITF8Buffer(value: i32, buffer: &mut &mut [u8]) -> io::Result<i32> {
        let (data, n) = Self::encode(value);
        let count = buffer.len().min(n);
        let (head, tail) = std::mem::take(buffer).split_at_mut(count);
        head.copy_from_slice(&data[..count]);
        *buffer = tail;
        if count != n {
            return Err(io::Error::new(
                ErrorKind::WriteZero,
                "BufferOverflowException",
            ));
        }
        Ok(n as i32 * 8)
    }

    /// Return a newly allocated byte[] holding exactly one encoding.
    pub fn writeUnsignedITF8Bytes(value: i32) -> Vec<u8> {
        let (data, n) = Self::encode(value);
        data[..n].to_vec()
    }
}
