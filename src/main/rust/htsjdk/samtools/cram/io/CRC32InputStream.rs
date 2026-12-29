//! Java CRC32 covers bytes delivered by reads. Skipping and resetting
//! affect only the delegate, and reread bytes contribute again.
#![allow(non_snake_case)]
use super::CramInput;
use crate::htsjdk::samtools::cram::thrown;
use crc32fast::Hasher;
use std::io::{self, Read};

pub struct CRC32InputStream<S> {
    input: S,
    crc: Hasher,
}
impl<S: CramInput> CRC32InputStream<S> {
    pub fn new(input: S) -> Self {
        Self {
            input,
            crc: Hasher::new(),
        }
    }
    pub fn getCRC32(&self) -> i32 {
        self.crc.clone().finalize() as i32
    }
    pub fn read(&mut self) -> io::Result<i32> {
        let value = self.input.read_byte()?;
        if value != -1 {
            self.crc.update(&[value as u8]);
        }
        Ok(value)
    }
    pub fn readBuffer(&mut self, data: &mut [u8]) -> io::Result<i32> {
        let count = self.input.read_bytes(data)?;
        if count != -1 {
            self.update(data, 0, count)?;
        }
        Ok(count)
    }
    pub fn readRange(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        let count = self.input.read_range(data, offset, length)?;
        // HTSJDK unconditionally calls CRC32.update in this overload.
        // A -1 result therefore raises a bounds error at EOF.
        self.update(data, offset, count)?;
        Ok(count)
    }
    fn update(&mut self, data: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let bytes = data
            .get(offset as usize..)
            .and_then(|s| s.get(..length as usize))
            .ok_or_else(|| thrown::array_range(std::io::ErrorKind::InvalidInput))?;
        self.crc.update(bytes);
        Ok(())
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
    pub fn reset(&mut self) -> io::Result<()> {
        self.input.reset_input()
    }
    pub fn markSupported(&self) -> bool {
        self.input.mark_supported()
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.input.close_input()
    }
}

impl<S: CramInput> CramInput for CRC32InputStream<S> {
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
        self.reset()
    }
    fn close_input(&mut self) -> io::Result<()> {
        self.close()
    }
}

impl<S: CramInput> Read for CRC32InputStream<S> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        Ok(self.readBuffer(data)?.max(0) as usize)
    }
}
