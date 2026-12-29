//! HTSJDK 5.0.0 byte reader. A slice can be used directly without copying.
#![allow(non_snake_case)]
use super::{input_stream_utils::range, CramInput};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind, Read};

pub struct CRAMByteReader<T = Vec<u8>> {
    buffer: T,
    position: usize,
    mark: usize,
}

impl<T: AsRef<[u8]>> CRAMByteReader<T> {
    pub fn new(buffer: T) -> Self {
        Self {
            buffer,
            position: 0,
            mark: 0,
        }
    }
    pub fn read(&mut self) -> i32 {
        if let Some(byte) = self.buffer.as_ref().get(self.position) {
            self.position += 1;
            i32::from(*byte)
        } else {
            -1
        }
    }
    pub fn readRange(&mut self, bytes: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        if self.available() == 0 {
            return Ok(-1);
        }
        let n = length.min(self.available());
        let dst = range(bytes, offset, n)?;
        let end = self.position + n as usize;
        dst.copy_from_slice(&self.buffer.as_ref()[self.position..end]);
        self.position = end;
        Ok(n)
    }
    /// Underflow is checked before consuming any bytes.
    pub fn readFully(&mut self, length: i32) -> io::Result<Vec<u8>> {
        self.readFullyReusing(length, Vec::new())
    }
    // Equivalence: EQH-CRAM-SERIES
    /// `readFully`, which uses the storage of `spare` for the bytes.
    pub(crate) fn readFullyReusing(
        &mut self,
        length: i32,
        mut spare: Vec<u8>,
    ) -> io::Result<Vec<u8>> {
        let remaining = self.available();
        if remaining < length {
            return Err(thrown::state(
                ErrorKind::UnexpectedEof,
                format!("Attempted to read {length} bytes but only {remaining} remain"),
            ));
        }
        if length < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                length.to_string(),
            ));
        }
        let end = self.position + length as usize;
        spare.clear();
        spare.extend_from_slice(&self.buffer.as_ref()[self.position..end]);
        self.position = end;
        Ok(spare)
    }
    pub fn available(&self) -> i32 {
        (self.buffer.as_ref().len() - self.position).min(i32::MAX as usize) as i32
    }
    pub fn getPosition(&self) -> i32 {
        self.position as i32
    }
    pub fn getBuffer(&self) -> &[u8] {
        self.buffer.as_ref()
    }
}
impl<T: AsRef<[u8]>> CramInput for CRAMByteReader<T> {
    fn read_byte(&mut self) -> io::Result<i32> {
        Ok(self.read())
    }
    fn read_bytes(&mut self, bytes: &mut [u8]) -> io::Result<i32> {
        let n = bytes.len().min(i32::MAX as usize) as i32;
        self.readRange(bytes, 0, n)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        Ok(self.available())
    }
    // When used as an InputStream, mirror ByteArrayInputStream's mark/reset.
    fn mark_supported(&self) -> bool {
        true
    }
    fn mark_input(&mut self, _limit: i32) -> io::Result<()> {
        self.mark = self.position;
        Ok(())
    }
    fn reset_input(&mut self) -> io::Result<()> {
        self.position = self.mark;
        Ok(())
    }
    fn skip_bytes(&mut self, length: i64) -> io::Result<i64> {
        let n = length.clamp(0, i64::from(self.available()));
        self.position += n as usize;
        Ok(n)
    }
}
impl<T: AsRef<[u8]>> Read for CRAMByteReader<T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        Ok(self.read_bytes(bytes)?.max(0) as usize)
    }
}
