//! External byte arrays have no in-band length. A zero-length read succeeds
//! without consulting or advancing the input stream.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::ExternalCodec;
use crate::htsjdk::samtools::cram::io::{CRAMByteReader, CRAMByteWriter};
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

pub struct ExternalByteArrayCodec<'a, T = Vec<u8>> {
    streams: ExternalCodec<'a, T>,
}
impl<'a> ExternalByteArrayCodec<'a> {
    pub fn new(
        input: Option<&'a mut CRAMByteReader>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self::withBuffer(input, output)
    }
}
impl<'a, T: AsRef<[u8]>> ExternalByteArrayCodec<'a, T> {
    pub fn withBuffer(
        input: Option<&'a mut CRAMByteReader<T>>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self {
            streams: ExternalCodec::withBuffer(input, output),
        }
    }
    pub fn writeBytes(&mut self, data: &[u8]) -> io::Result<()> {
        self.streams.writer("write(byte[])")?.writeBuffer(data);
        Ok(())
    }
}
impl<T: AsRef<[u8]>> CRAMCodec<Vec<u8>> for ExternalByteArrayCodec<'_, T> {
    fn read(&mut self) -> io::Result<Vec<u8>> {
        Err(thrown::runtime(
            ErrorKind::Unsupported,
            "Cannot read byte array of unknown length.",
        ))
    }
    fn readLength(&mut self, length: i32) -> io::Result<Vec<u8>> {
        self.readReusing(Some(length), Vec::new())
    }
    // Equivalence: EQH-CRAM-SERIES
    fn readReusing(&mut self, length: Option<i32>, mut spare: Vec<u8>) -> io::Result<Vec<u8>> {
        let Some(length) = length else {
            return self.read();
        };
        if length == 0 {
            spare.clear();
            return Ok(spare);
        }
        self.streams
            .reader("readFully(int)")?
            .readFullyReusing(length, spare)
    }
    fn write(&mut self, value: Vec<u8>) -> io::Result<()> {
        self.writeBytes(&value)
    }
}
