//! HTSJDK 5.0.0 variable-length encoding of all 64 bits of a Java long.
#![allow(non_snake_case)]
use super::CramInput;
use std::io::{self, ErrorKind, Write};

#[derive(Default, Debug)]
pub struct LTF8;
impl LTF8 {
    pub const MAX_BYTES: i32 = 9;
    pub const MAX_BITS: i32 = 8 * Self::MAX_BYTES;
    pub const fn new() -> Self {
        Self
    }

    /// Both the InputStream and CRAMByteReader overloads test only the
    /// initial byte for EOF. The upper continuation bytes are masked.
    pub fn readUnsignedLTF8(input: &mut (impl CramInput + ?Sized)) -> io::Result<i64> {
        let first = input.read_byte()?;
        if first < 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let extra = (first as u8).leading_ones();
        let mut value = i64::from(first & (0x7f >> extra));
        for index in (0..extra).rev() {
            let next = i64::from(input.read_byte()?);
            let byte = if index >= 3 { next & 255 } else { next };
            value = (value << 8) | byte;
        }
        Ok(value)
    }

    /// The leading one bits select zero through eight additional bytes.
    /// OutputStream and CRAMByteWriter both report the encoded size in bits.
    pub fn writeUnsignedLTF8(value: i64, output: &mut (impl Write + ?Sized)) -> io::Result<i32> {
        let x = value as u64;
        let bits = 64 - x.leading_zeros();
        let extra = (bits.saturating_sub(1) / 7).min(8);
        let header = if extra == 8 {
            0xff
        } else {
            (0xff00u16 >> extra) as u8 | (x >> (8 * extra)) as u8
        };
        output.write_all(&[header])?;
        for &byte in &x.to_be_bytes()[8 - extra as usize..] {
            output.write_all(&[byte])?;
        }
        Ok((extra as i32 + 1) * 8)
    }
}
