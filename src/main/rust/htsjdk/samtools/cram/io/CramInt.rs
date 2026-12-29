//! Fixed-width, little-endian integer I/O from HTSJDK 5.0.0.
#![allow(non_snake_case)]
use super::{input_stream_utils::next_buffer, CramInput};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, Write};

#[derive(Default, Debug)]
pub struct CramInt;
impl CramInt {
    pub const fn new() -> Self {
        Self
    }

    /// The stream overload combines four single-byte reads, including
    /// Java's -1 result for each missing byte at EOF.
    pub fn readInt32(input: &mut (impl CramInput + ?Sized)) -> io::Result<i32> {
        let mut value = 0;
        for shift in [0, 8, 16, 24] {
            value |= input.read_byte()? << shift;
        }
        Ok(value)
    }
    /// The array overload requires exactly four bytes.
    pub fn readInt32Bytes(data: &[u8]) -> io::Result<i32> {
        Ok(i32::from_le_bytes(data.try_into().map_err(|_| {
            thrown::argument(
                std::io::ErrorKind::InvalidInput,
                "Expecting a 4-byte integer. ",
            )
        })?))
    }
    /// ByteBuffer.get() consumes the available prefix before underflow.
    pub fn readInt32Buffer(buffer: &mut &[u8]) -> io::Result<i32> {
        let mut value = 0;
        for shift in [0, 8, 16, 24] {
            value |= next_buffer(buffer)? << shift;
        }
        Ok(value)
    }
    pub fn writeInt32(value: i32, output: &mut (impl Write + ?Sized)) -> io::Result<i32> {
        for byte in value.to_le_bytes() {
            output.write_all(&[byte])?;
        }
        Ok(32)
    }
    pub const fn writeInt32Bytes(value: i32) -> [u8; 4] {
        value.to_le_bytes()
    }
}
