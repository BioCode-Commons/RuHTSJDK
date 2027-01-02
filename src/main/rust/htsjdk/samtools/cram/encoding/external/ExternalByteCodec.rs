//! An external byte is signed. Reading past the block end yields -1, just like a stored 0xff.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::ExternalCodec;
use crate::htsjdk::samtools::cram::io::{CRAMByteReader, CRAMByteWriter};
use std::io;

pub struct ExternalByteCodec<'a, T = Vec<u8>> {
    streams: ExternalCodec<'a, T>,
}
impl<'a> ExternalByteCodec<'a> {
    pub fn new(
        input: Option<&'a mut CRAMByteReader>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self::withBuffer(input, output)
    }
}
impl<'a, T: AsRef<[u8]>> ExternalByteCodec<'a, T> {
    pub(crate) fn withBuffer(
        input: Option<&'a mut CRAMByteReader<T>>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self {
            streams: ExternalCodec::withBuffer(input, output),
        }
    }
}
impl<T: AsRef<[u8]>> CRAMCodec<i8> for ExternalByteCodec<'_, T> {
    fn read(&mut self) -> io::Result<i8> {
        Ok(self.streams.reader("read()")?.read() as i8)
    }
    fn write(&mut self, value: i8) -> io::Result<()> {
        self.streams.writer("write(int)")?.write(i32::from(value));
        Ok(())
    }
}
