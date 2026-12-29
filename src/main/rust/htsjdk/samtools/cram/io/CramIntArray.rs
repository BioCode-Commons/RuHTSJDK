//! Length-prefixed arrays and lists of ITF8 values from HTSJDK 5.0.0.
#![allow(non_snake_case)]
use super::{input_stream_utils::invalid, CramInput, ITF8};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, Write};

#[derive(Default, Debug)]
pub struct CramIntArray;
impl CramIntArray {
    pub const fn new() -> Self {
        Self
    }

    fn read(input: &mut (impl CramInput + ?Sized), list: bool) -> io::Result<Vec<i32>> {
        let size = ITF8::readUnsignedITF8(input)?;
        if size < 0 {
            return Err(thrown::argument(
                std::io::ErrorKind::InvalidInput,
                if list {
                    format!("Illegal Capacity: {size}")
                } else {
                    size.to_string()
                },
            ));
        }
        // A short input with an invalid large length should fail on the
        // missing value before allocating the entire advertised array.
        let mut values = Vec::with_capacity(size.min(8192) as usize);
        for _ in 0..size {
            values.push(ITF8::readUnsignedITF8(input)?);
        }
        Ok(values)
    }

    pub fn array(input: &mut (impl CramInput + ?Sized)) -> io::Result<Vec<i32>> {
        Self::read(input, false)
    }
    pub fn arrayAsList(input: &mut (impl CramInput + ?Sized)) -> io::Result<Vec<i32>> {
        Self::read(input, true)
    }

    /// Both Java array and List overloads encode the length and then each
    /// value. The returned bit count follows signed Java int wraparound.
    pub fn write(values: impl AsRef<[i32]>, output: &mut (impl Write + ?Sized)) -> io::Result<i32> {
        let values = values.as_ref();
        let size =
            i32::try_from(values.len()).map_err(|_| invalid("Array exceeds Java int range"))?;
        let mut bits = ITF8::writeUnsignedITF8(size, output)?;
        for &value in values {
            bits = bits.wrapping_add(ITF8::writeUnsignedITF8(value, output)?);
        }
        Ok(bits)
    }
}
