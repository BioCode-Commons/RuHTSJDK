/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Packed CRAM bits. Raw byte writes go straight to the sink, even when
//! a partial byte is pending. Call flush or close to emit that last byte.
#![allow(non_snake_case)]
use super::{input_stream_utils::invalid, BitOutputStream};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, Write};

pub struct DefaultBitOutputStream<W> {
    out: W,
    close_sink: Option<fn(&mut W) -> io::Result<()>>,
    byte: u8,
    buffered: u32,
}

impl<W: Write> DefaultBitOutputStream<W> {
    pub(crate) fn getMut(&mut self) -> &mut W {
        &mut self.out
    }
    pub(crate) fn getRef(&self) -> &W {
        &self.out
    }

    pub fn new(out: W) -> Self {
        Self {
            out,
            close_sink: None,
            byte: 0,
            buffered: 0,
        }
    }
    /// Rust Write has no close method. Use this constructor for sinks that
    /// need an explicit close after flushing, in addition to normal Drop.
    pub fn withClose(out: W, close: fn(&mut W) -> io::Result<()>) -> Self {
        Self {
            close_sink: Some(close),
            ..Self::new(out)
        }
    }

    /// Java write(int) bypasses bit packing.
    pub fn write(&mut self, value: i32) -> io::Result<()> {
        self.out.write_all(&[value as u8])
    }
    /// Java write(byte) bypasses bit packing.
    pub fn writeByte(&mut self, value: i8) -> io::Result<()> {
        self.write(i32::from(value))
    }
    pub fn writeBuffer(&mut self, data: &[u8]) -> io::Result<()> {
        self.out.write_all(data)
    }
    pub fn writeRange(&mut self, data: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let bytes = data
            .get(offset as usize..)
            .and_then(|s| s.get(..length as usize))
            .ok_or_else(|| thrown::index(std::io::ErrorKind::InvalidInput))?;
        self.writeBuffer(bytes)
    }

    /// Java takes a substring of the unpadded binary representation. It
    /// throws when the representation is shorter than the pending bit count.
    #[allow(clippy::inherent_to_string)]
    pub fn toString(&self) -> io::Result<String> {
        let digits = format!("{:b}", self.byte);
        let bits = digits
            .get(..self.buffered as usize)
            .ok_or_else(|| invalid("StringIndexOutOfBoundsException"))?;
        Ok(format!("DefaultBitOutputStream: {bits}"))
    }

    pub fn writeLongBits(&mut self, value: i64, length: i32) -> io::Result<()> {
        if !(0..=64).contains(&length) {
            return Err(invalid(format!(
                "Expecting 1 to 64 bits, got: value={value}, nofBits={length}"
            )));
        }
        self.pack(value as u64, length)
    }
    pub fn writeBits(&mut self, value: i32, length: i32) -> io::Result<()> {
        self.write_int_LSB_0(value, length)
    }
    pub(crate) fn write_int_LSB_0(&mut self, value: i32, length: i32) -> io::Result<()> {
        if !(0..=32).contains(&length) {
            return Err(invalid("Expecting 1 to 32 bits."));
        }
        self.pack(value as u32 as u64, length)
    }
    fn pack(&mut self, value: u64, mut length: i32) -> io::Result<()> {
        while length >= 8 {
            length -= 8;
            self.pack_byte((value >> length) as u8)?;
        }
        if length != 0 {
            self.writeByteBits(value as i8, length)?;
        }
        Ok(())
    }
    fn pack_byte(&mut self, value: u8) -> io::Result<()> {
        if self.buffered == 0 {
            return self.out.write_all(&[value]);
        }
        self.byte |= value >> self.buffered;
        self.out.write_all(&[self.byte])?;
        self.byte = value << (8 - self.buffered);
        Ok(())
    }
    pub fn writeByteBits(&mut self, value: i8, length: i32) -> io::Result<()> {
        if !(0..=8).contains(&length) {
            return Err(invalid("Expecting 0 to 8 bits."));
        }
        if length == 8 {
            return self.pack_byte(value as u8);
        }
        let n = length as u32;
        if self.buffered == 0 {
            self.byte = ((value as u32) << (8 - n)) as u8;
            self.buffered = n;
            return Ok(());
        }
        if n == 0 {
            // Only the byte overload indexes bitMasks[8] on a zero-width
            // write into a partially filled buffer.
            return Err(thrown::array_index(
                std::io::ErrorKind::InvalidInput,
                "Index 8 out of bounds for length 8",
            ));
        }
        let bits = value as u8 & ((1u8 << n) - 1);
        let total = self.buffered + n;
        if total > 8 {
            let remaining = total - 8;
            self.byte |= bits >> remaining;
            self.out.write_all(&[self.byte])?;
            self.byte = bits << (8 - remaining);
            self.buffered = remaining;
        } else if total == 8 {
            self.byte |= bits;
            self.out.write_all(&[self.byte])?;
            self.buffered = 0;
        } else {
            self.byte |= bits << (8 - total);
            self.buffered = total;
        }
        Ok(())
    }
    pub fn writeBit(&mut self, bit: bool) -> io::Result<()> {
        self.writeByteBits(bit as i8, 1)
    }
    pub fn writeRepeatedBit(&mut self, bit: bool, repeat: i64) -> io::Result<()> {
        for _ in 0..repeat {
            self.writeBit(bit)?;
        }
        Ok(())
    }
    pub fn flush(&mut self) -> io::Result<()> {
        if self.buffered > 0 {
            self.out.write_all(&[self.byte])?;
        }
        self.buffered = 0;
        self.out.flush()
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.flush()?;
        if let Some(close) = self.close_sink {
            close(&mut self.out)?;
        }
        Ok(())
    }
}

impl<W: Write> BitOutputStream for DefaultBitOutputStream<W> {
    fn writeBits(&mut self, value: i32, length: i32) -> io::Result<()> {
        self.writeBits(value, length)
    }
    fn writeLongBits(&mut self, value: i64, length: i32) -> io::Result<()> {
        self.writeLongBits(value, length)
    }
    fn writeByteBits(&mut self, value: i8, length: i32) -> io::Result<()> {
        self.writeByteBits(value, length)
    }
    fn writeBit(&mut self, bit: bool) -> io::Result<()> {
        self.writeBit(bit)
    }
    fn writeRepeatedBit(&mut self, bit: bool, repeat: i64) -> io::Result<()> {
        self.writeRepeatedBit(bit, repeat)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.flush()
    }
    fn close(&mut self) -> io::Result<()> {
        self.close()
    }
}

impl<W: Write> Write for DefaultBitOutputStream<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.out.write(data)
    }
    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.writeBuffer(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
