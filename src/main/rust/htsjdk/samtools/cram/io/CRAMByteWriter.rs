//! HTSJDK 5.0.0 growable in-memory byte output.
#![allow(non_snake_case)]
use super::input_stream_utils::invalid;
use std::io::{self, Write};

pub struct CRAMByteWriter {
    bytes: Vec<u8>,
}
impl Default for CRAMByteWriter {
    fn default() -> Self {
        Self::new()
    }
}
impl CRAMByteWriter {
    pub fn new() -> Self {
        Self {
            bytes: Vec::with_capacity(256),
        }
    }
    pub fn withCapacity(capacity: i32) -> io::Result<Self> {
        if capacity < 0 {
            return Err(invalid(capacity.to_string()));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(capacity as usize)
            .map_err(io::Error::other)?;
        Ok(Self { bytes })
    }
    pub fn write(&mut self, value: i32) {
        self.bytes.push(value as u8);
    }
    pub fn writeBuffer(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }
    pub fn writeRange(&mut self, bytes: &[u8], offset: i32, length: i32) -> io::Result<()> {
        let data = bytes
            .get(offset as usize..)
            .and_then(|x| x.get(..length as usize))
            .ok_or_else(|| invalid("ArrayIndexOutOfBoundsException"))?;
        self.writeBuffer(data);
        Ok(())
    }
    // Internal compression needs a temporary read-only view. Keep the
    // independent snapshot contract of toByteArray for public callers.
    pub(in crate::htsjdk::samtools::cram) fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn toByteArray(&self) -> Vec<u8> {
        self.bytes.clone()
    }
    pub fn size(&self) -> i32 {
        self.bytes.len() as i32
    }
    pub fn getPosition(&self) -> i32 {
        self.size()
    }
    pub fn reset(&mut self) {
        self.bytes.clear();
    }
}
impl Write for CRAMByteWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.writeBuffer(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
