//! Values in this external block end with one delimiter byte. A failed scan leaves the cursor unchanged.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::ExternalCodec;
use crate::htsjdk::samtools::cram::io::{CRAMByteReader, CRAMByteWriter};
use crate::htsjdk::samtools::cram::CRAMException;
use std::io;

pub struct ByteArrayStopCodec<'a, T = Vec<u8>> {
    streams: ExternalCodec<'a, T>,
    stop: u8,
}
impl<'a> ByteArrayStopCodec<'a> {
    pub fn new(
        input: Option<&'a mut CRAMByteReader>,
        output: Option<&'a mut CRAMByteWriter>,
        stop: i8,
    ) -> Self {
        Self::withBuffer(input, output, stop)
    }
}
impl<'a, T: AsRef<[u8]>> ByteArrayStopCodec<'a, T> {
    pub fn withBuffer(
        input: Option<&'a mut CRAMByteReader<T>>,
        output: Option<&'a mut CRAMByteWriter>,
        stop: i8,
    ) -> Self {
        Self {
            streams: ExternalCodec::withBuffer(input, output),
            stop: stop as u8,
        }
    }
    /// As in HTSJDK the caller must keep the delimiter out of the payload.
    pub fn writeBytes(&mut self, data: &[u8]) -> io::Result<()> {
        let writer = self.streams.writer("write(byte[])")?;
        writer.writeBuffer(data);
        writer.write(i32::from(self.stop));
        Ok(())
    }
}
impl<T: AsRef<[u8]>> CRAMCodec<Vec<u8>> for ByteArrayStopCodec<'_, T> {
    fn read(&mut self) -> io::Result<Vec<u8>> {
        self.readReusing(None, Vec::new())
    }
    // Equivalence: EQH-CRAM-SERIES
    fn readReusing(&mut self, length: Option<i32>, spare: Vec<u8>) -> io::Result<Vec<u8>> {
        if let Some(length) = length {
            return self.readLength(length);
        }
        let reader = self.streams.reader("getBuffer()")?;
        let start = reader.getPosition() as usize;
        let data = &reader.getBuffer()[start..];
        let length = data.iter().position(|&b| b == self.stop).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                CRAMException::withMessage(format!(
                    "Stop byte 0x{:x} not found in external block (scanned {} bytes)",
                    self.stop,
                    data.len()
                )),
            )
        })?;
        let value = reader.readFullyReusing(length as i32, spare)?;
        reader.read();
        Ok(value)
    }
    fn write(&mut self, value: Vec<u8>) -> io::Result<()> {
        self.writeBytes(&value)
    }
}
