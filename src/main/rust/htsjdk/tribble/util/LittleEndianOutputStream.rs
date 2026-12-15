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

//! HTSJDK 5.0.0 little-endian output. The Java counter advances after each
//! complete primitive, even when writing a primitive requires several calls.
#![allow(non_snake_case)]
use std::io::{self, ErrorKind, Write};

pub struct LittleEndianOutputStream<W> {
    output: Option<W>,
    written: i64,
}

impl<W: Write> LittleEndianOutputStream<W> {
    pub fn new(output: W) -> Self {
        Self {
            output: Some(output),
            written: 0,
        }
    }

    fn output(&mut self) -> io::Result<&mut W> {
        self.output
            .as_mut()
            .ok_or_else(|| io::Error::new(ErrorKind::BrokenPipe, "Stream closed"))
    }

    fn emit(&mut self, bytes: impl IntoIterator<Item = u8>) -> io::Result<()> {
        let output = self.output()?;
        let mut count = 0i64;
        for byte in bytes {
            output.write_all(&[byte])?;
            count += 1;
        }
        self.written = self.written.wrapping_add(count);
        Ok(())
    }

    /// FilterOutputStream.write(int).
    pub fn write(&mut self, b: i32) -> io::Result<()> {
        self.writeByte(b)
    }

    /// FilterOutputStream.write(byte[]).
    pub fn writeBuffer(&mut self, data: &[u8]) -> io::Result<()> {
        self.output()?.write_all(data)?;
        self.written = self.written.wrapping_add(data.len() as i64);
        Ok(())
    }

    /// FilterOutputStream.write(byte[], int, int).
    pub fn writeRange(&mut self, data: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let bytes = data
            .get(offset as usize..)
            .and_then(|r| r.get(..length as usize))
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "IndexOutOfBoundsException"))?;
        self.writeBuffer(bytes)
    }

    pub fn writeBoolean(&mut self, b: bool) -> io::Result<()> {
        self.write(i32::from(b))
    }
    pub fn writeByte(&mut self, b: i32) -> io::Result<()> {
        self.emit([b as u8])
    }
    pub fn writeShort(&mut self, s: i32) -> io::Result<()> {
        self.emit((s as u16).to_le_bytes())
    }
    pub fn writeChar(&mut self, c: i32) -> io::Result<()> {
        self.writeShort(c)
    }
    pub fn writeInt(&mut self, i: i32) -> io::Result<()> {
        self.emit(i.to_le_bytes())
    }
    pub fn writeLong(&mut self, l: i64) -> io::Result<()> {
        self.emit(l.to_le_bytes())
    }

    /// Float.floatToIntBits uses one canonical NaN bit pattern.
    pub fn writeFloat(&mut self, value: f32) -> io::Result<()> {
        let bits = if value.is_nan() {
            0x7fc0_0000
        } else {
            value.to_bits()
        };
        self.writeInt(bits as i32)
    }

    /// Double.doubleToLongBits also canonicalizes signaling and signed NaNs.
    pub fn writeDouble(&mut self, value: f64) -> io::Result<()> {
        let bits = if value.is_nan() {
            0x7ff8_0000_0000_0000
        } else {
            value.to_bits()
        };
        self.writeLong(bits as i64)
    }

    /// Emit the low byte of every Java UTF-16 code unit.
    pub fn writeBytes(&mut self, s: &str) -> io::Result<()> {
        self.emit(s.encode_utf16().map(|unit| unit as u8))
    }

    pub fn writeString(&mut self, s: &str) -> io::Result<()> {
        self.writeBytes(s)?;
        self.write(0)
    }

    pub const fn getWrittenCount(&self) -> i64 {
        self.written
    }

    /// Change only the logical counter, without moving the output cursor.
    pub fn setWrittenCount(&mut self, count: i64) {
        self.written = count;
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.output()?.flush()
    }

    pub fn close(&mut self) -> io::Result<()> {
        if self.output.is_some() {
            self.flush()?;
            self.output = None;
        }
        Ok(())
    }
}

impl<W: Write> Write for LittleEndianOutputStream<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.output()?.write(bytes)?;
        self.written = self.written.wrapping_add(n as i64);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
