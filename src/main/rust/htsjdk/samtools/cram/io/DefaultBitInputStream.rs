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

//! Bit reads refill on demand. Ordinary byte operations bypass buffered
//! bits, as inherited DataInputStream operations do in HTSJDK.
#![allow(non_snake_case)]
use super::{BitInputStream, CramInput};
use crate::htsjdk::samtools::{cram::thrown, util::RuntimeEOFException};
use std::io::{self, ErrorKind, Read};

pub struct DefaultBitInputStream<S> {
    input: S,
    buffered: i32,
    byte: i32,
}

fn eof() -> io::Error {
    io::Error::new(
        ErrorKind::UnexpectedEof,
        RuntimeEOFException::withMessage("End of stream."),
    )
}

fn right_bits(n: i32, value: i32) -> i32 {
    value & 1i32.wrapping_shl(n as u32).wrapping_sub(1)
}

fn mask(n: i32) -> io::Result<i64> {
    if !(0..=8).contains(&n) {
        return Err(thrown::array_index(
            ErrorKind::InvalidInput,
            format!("Index {n} out of bounds for length 9"),
        ));
    }
    Ok((1i64 << n) - 1)
}

impl DefaultBitInputStream<super::CRAMByteReader> {
    // Equivalence: EQH-CRAM-AHEAD
    /// The slice's private reader has never been marked.
    pub(crate) fn rewind(&mut self) -> io::Result<()> {
        self.reset();
        self.input.reset_input()
    }
}

impl<S: CramInput> DefaultBitInputStream<S> {
    pub fn new(input: S) -> Self {
        Self {
            input,
            buffered: 0,
            byte: 0,
        }
    }

    pub fn readBit(&mut self) -> io::Result<bool> {
        self.buffered = self.buffered.wrapping_sub(1);
        if self.buffered < 0 {
            // These state changes precede the EOF check in the Java reader.
            self.buffered = 7;
            self.byte = self.input.read_byte()?;
            if self.byte == -1 {
                return Err(eof());
            }
        }
        Ok((self.byte as u32).wrapping_shr(self.buffered as u32) & 1 != 0)
    }

    pub fn readBits(&mut self, mut n: i32) -> io::Result<i32> {
        if n == 0 {
            return Ok(0);
        }
        let mut x = 0;
        while n > self.buffered {
            n = n.wrapping_sub(self.buffered);
            x |= right_bits(self.buffered, self.byte).wrapping_shl(n as u32);
            self.byte = self.input.read_byte()?;
            if self.byte == -1 {
                return Err(eof());
            }
            self.buffered = 8;
        }
        self.buffered = self.buffered.wrapping_sub(n);
        let tail = (self.byte as u32).wrapping_shr(self.buffered as u32);
        Ok(x | right_bits(n, tail as i32))
    }

    pub fn readLongBits(&mut self, mut n: i32) -> io::Result<i64> {
        if n > 64 {
            return Err(thrown::runtime(
                ErrorKind::InvalidInput,
                "More then 64 bits are requested in one read from bit stream.",
            ));
        }
        if n == 0 {
            return Ok(0);
        }
        // This overload uses a local copy. A failed refill leaves the
        // instance's previous byte in place, unlike readBits.
        let mut byte = i64::from(self.byte);
        let mut x = 0;
        if self.buffered == 0 {
            byte = i64::from(self.input.read_byte()?);
            if byte == -1 {
                return Err(eof());
            }
            self.buffered = 8;
        }
        byte &= mask(self.buffered)?;
        while n > self.buffered {
            n -= self.buffered;
            x |= byte.wrapping_shl(n as u32);
            byte = i64::from(self.input.read_byte()?);
            if byte == -1 {
                return Err(eof());
            }
            self.buffered = 8;
        }
        self.buffered = self.buffered.wrapping_sub(n);
        self.byte = (byte & mask(self.buffered)?) as i32;
        Ok(x | ((byte as u64 >> self.buffered) as i64))
    }

    /// Discard partial bits without resetting the underlying input.
    pub fn reset(&mut self) {
        self.buffered = 0;
        self.byte = 0;
    }
    pub fn read(&mut self) -> io::Result<i32> {
        self.input.read_byte()
    }
    pub fn readBuffer(&mut self, data: &mut [u8]) -> io::Result<i32> {
        let n = data.len().min(i32::MAX as usize) as i32;
        self.input.read_range(data, 0, n)
    }
    pub fn readRange(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.input.read_range(data, offset, length)
    }
    pub fn skip(&mut self, length: i64) -> io::Result<i64> {
        self.input.skip_bytes(length)
    }
    pub fn available(&self) -> io::Result<i32> {
        self.input.available_bytes()
    }
    pub fn mark(&mut self, limit: i32) -> io::Result<()> {
        self.input.mark_input(limit)
    }
    pub fn markSupported(&self) -> bool {
        self.input.mark_supported()
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.input.close_input()
    }
}

impl<S: CramInput> BitInputStream for DefaultBitInputStream<S> {
    fn readBit(&mut self) -> io::Result<bool> {
        self.readBit()
    }
    fn readBits(&mut self, length: i32) -> io::Result<i32> {
        self.readBits(length)
    }
    fn readLongBits(&mut self, length: i32) -> io::Result<i64> {
        self.readLongBits(length)
    }
    fn close(&mut self) -> io::Result<()> {
        self.close()
    }
}

impl<S: CramInput> CramInput for DefaultBitInputStream<S> {
    fn read_byte(&mut self) -> io::Result<i32> {
        self.read()
    }
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        self.readBuffer(data)
    }
    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.readRange(data, offset, length)
    }
    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        self.skip(length)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        self.available()
    }
    fn mark_supported(&self) -> bool {
        self.markSupported()
    }
    fn mark_input(&mut self, limit: i32) -> io::Result<()> {
        self.mark(limit)
    }
    fn reset_input(&mut self) -> io::Result<()> {
        self.reset();
        Ok(())
    }
    fn close_input(&mut self) -> io::Result<()> {
        self.close()
    }
}

impl<S: CramInput> Read for DefaultBitInputStream<S> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        Ok(self.readBuffer(bytes)?.max(0) as usize)
    }
}
