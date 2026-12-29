//! Update the checksum before each Java-style write, even when the
//! underlying output subsequently fails.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::thrown;
use crc32fast::Hasher;
use std::io::{self, Write};

pub struct CRC32OutputStream<W> {
    out: W,
    crc: Hasher,
    closed: bool,
    close_sink: Option<fn(&mut W) -> io::Result<()>>,
}
impl<W: Write> CRC32OutputStream<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            crc: Hasher::new(),
            closed: false,
            close_sink: None,
        }
    }
    /// Use an explicit close operation for sinks that require it. Ordinary
    /// Rust sinks are flushed by close and released by Drop.
    pub fn withClose(out: W, close: fn(&mut W) -> io::Result<()>) -> Self {
        Self {
            close_sink: Some(close),
            ..Self::new(out)
        }
    }
    pub fn write(&mut self, value: i32) -> io::Result<()> {
        self.writeBuffer(&[value as u8])
    }
    pub fn writeBuffer(&mut self, data: &[u8]) -> io::Result<()> {
        self.crc.update(data);
        self.out.write_all(data)
    }
    pub fn writeRange(&mut self, data: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let bytes = data
            .get(offset as usize..)
            .and_then(|s| s.get(..length as usize))
            .ok_or_else(|| thrown::array_range(std::io::ErrorKind::InvalidInput))?;
        self.writeBuffer(bytes)
    }
    pub fn getLongCrc32(&self) -> i64 {
        i64::from(self.crc.clone().finalize())
    }
    pub fn getCrc32_BigEndian(&self) -> [u8; 4] {
        self.crc.clone().finalize().to_be_bytes()
    }
    pub fn getCrc32_LittleEndian(&self) -> [u8; 4] {
        self.crc.clone().finalize().to_le_bytes()
    }
    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
    pub fn close(&mut self) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let flushed = self.flush();
        if let Some(close) = self.close_sink {
            close(&mut self.out)?;
        }
        flushed
    }
}

impl<W: Write> Write for CRC32OutputStream<W> {
    /// Rust permits a short successful write. Count its accepted prefix so
    /// that a retry of the remainder contributes exactly once.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.out.write(data)?;
        self.crc.update(&data[..n]);
        Ok(n)
    }
    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.writeBuffer(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Self::flush(self)
    }
}
