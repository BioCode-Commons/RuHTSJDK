/*
 * Adapted from example code in
 * Title: Hardcore Java
 * Title: Java I/O
 * Second Edition: May 2006
 * ISBN 10: 0-596-52750-0
 * ISBN 13: 9780596527501
 *
 * http://www.javafaq.nu/java-example-code-1078.html
 *
 */

//! Numeric input and NUL-terminated string decoding from HTSJDK 5.0.0.
#![allow(non_snake_case)]
use std::io::{self, ErrorKind, Read};

pub struct LittleEndianInputStream<R> {
    input: Option<R>,
}

impl<R: Read> LittleEndianInputStream<R> {
    pub fn new(input: R) -> Self {
        Self { input: Some(input) }
    }

    /// FilterInputStream.read() returns an unsigned byte or -1 at EOF.
    pub fn read(&mut self) -> io::Result<i32> {
        let mut byte = [0u8];
        if self.readBuffer(&mut byte)? < 0 {
            Ok(-1)
        } else {
            Ok(i32::from(byte[0]))
        }
    }

    /// FilterInputStream.read(byte[]).
    pub fn readBuffer(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
        let n = i32::try_from(buffer.len())
            .map_err(|_| io::Error::new(ErrorKind::InvalidInput, "Array exceeds Java int range"))?;
        self.readRange(buffer, 0, n)
    }

    /// FilterInputStream.read(byte[], int, int).
    pub fn readRange(&mut self, buffer: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        let dst = buffer
            .get_mut(offset as usize..)
            .and_then(|r| r.get_mut(..length as usize))
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "IndexOutOfBoundsException"))?;
        loop {
            match Read::read(self, dst) {
                Ok(0) if length != 0 => return Ok(-1),
                Ok(n) => return Ok(n as i32),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Preserve Java's signed byte result, including -1 for a literal 0xff.
    /// Actual EOF is an error, distinct from the signed value.
    pub fn readByte(&mut self) -> io::Result<i8> {
        let value = self.read()?;
        if value < 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        Ok(value as i8)
    }

    pub fn readShort(&mut self) -> io::Result<i16> {
        Ok(i16::from_le_bytes([
            self.read()? as u8,
            self.readByte()? as u8,
        ]))
    }

    pub fn readInt(&mut self) -> io::Result<i32> {
        // The original checks only the last single-byte read for EOF.
        Ok(i32::from_le_bytes([
            self.read()? as u8,
            self.read()? as u8,
            self.read()? as u8,
            self.readByte()? as u8,
        ]))
    }

    pub fn readLong(&mut self) -> io::Result<i64> {
        // Read the available prefix even for a short slice. Some native
        // read_exact implementations would fail without consuming it.
        let mut bytes = [0u8; 8];
        let mut n = 0;
        while n < 8 {
            let count = self.readRange(&mut bytes, n, 8 - n)?;
            if count < 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            n += count;
        }
        Ok(i64::from_le_bytes(bytes))
    }

    pub fn readFloat(&mut self) -> io::Result<f32> {
        Ok(f32::from_bits(self.readInt()? as u32))
    }

    pub fn readDouble(&mut self) -> io::Result<f64> {
        Ok(f64::from_bits(self.readLong()? as u64))
    }

    /// A byte with its high bit set is consumed and then treated as EOF,
    /// matching the signed-byte test in HTSJDK's string reader.
    pub fn readString(&mut self) -> io::Result<String> {
        let mut s = String::new();
        loop {
            match self.readByte()? {
                0 => return Ok(s),
                value if value < 0 => return Err(ErrorKind::UnexpectedEof.into()),
                value => s.push(char::from(value as u8)),
            }
        }
    }

    pub fn close(&mut self) {
        self.input = None;
    }
}

impl<R: Read> Read for LittleEndianInputStream<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.input
            .as_mut()
            .ok_or_else(|| io::Error::new(ErrorKind::BrokenPipe, "Stream closed"))?
            .read(buffer)
    }
}
