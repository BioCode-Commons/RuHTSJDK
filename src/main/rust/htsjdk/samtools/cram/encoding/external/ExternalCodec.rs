//! External block codecs borrow a byte reader, a byte writer, or both.
//! The reader may hold an owned buffer or a borrowed byte slice.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::io::{CRAMByteReader, CRAMByteWriter};
use std::io::{self, ErrorKind};

pub struct ExternalCodec<'a, T = Vec<u8>> {
    input: Option<&'a mut CRAMByteReader<T>>,
    output: Option<&'a mut CRAMByteWriter>,
}
impl<'a> ExternalCodec<'a> {
    pub fn new(
        input: Option<&'a mut CRAMByteReader>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self::withBuffer(input, output)
    }
}
impl<'a, T: AsRef<[u8]>> ExternalCodec<'a, T> {
    pub(crate) fn withBuffer(
        input: Option<&'a mut CRAMByteReader<T>>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self { input, output }
    }
    pub(super) fn reader(&mut self, op: &str) -> io::Result<&mut CRAMByteReader<T>> {
        self.input.as_deref_mut().ok_or_else(||io::Error::new(
            ErrorKind::InvalidInput,
            format!("Cannot invoke \"htsjdk.samtools.cram.io.CRAMByteReader.{op}\" because \"this.inputReader\" is null")
        ))
    }
    pub(super) fn writer(&mut self, op: &str) -> io::Result<&mut CRAMByteWriter> {
        self.output.as_deref_mut().ok_or_else(||io::Error::new(
            ErrorKind::InvalidInput,
            format!("Cannot invoke \"htsjdk.samtools.cram.io.CRAMByteWriter.{op}\" because \"this.outputWriter\" is null")
        ))
    }
}
