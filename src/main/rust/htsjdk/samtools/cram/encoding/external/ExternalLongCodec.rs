//! An external long uses the LTF8 stream form, including its short-read behavior.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::ExternalCodec;
use crate::htsjdk::samtools::cram::io::{CRAMByteReader, CRAMByteWriter, LTF8};
use crate::htsjdk::samtools::util::RuntimeEOFException;
use std::io;

pub struct ExternalLongCodec<'a, T = Vec<u8>> {
    streams: ExternalCodec<'a, T>,
}
impl<'a> ExternalLongCodec<'a> {
    pub fn new(
        input: Option<&'a mut CRAMByteReader>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self::withBuffer(input, output)
    }
}
impl<'a, T: AsRef<[u8]>> ExternalLongCodec<'a, T> {
    pub(crate) fn withBuffer(
        input: Option<&'a mut CRAMByteReader<T>>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self {
            streams: ExternalCodec::withBuffer(input, output),
        }
    }
}
impl<T: AsRef<[u8]>> CRAMCodec<i64> for ExternalLongCodec<'_, T> {
    fn read(&mut self) -> io::Result<i64> {
        // A null stream is diagnosed inside the static reader or writer helper.
        let reader = self.streams.reader("read()").map_err(|e| {
            io::Error::new(
                e.kind(),
                r#"Cannot invoke "htsjdk.samtools.cram.io.CRAMByteReader.read()" because "reader" is null"#,
            )
        })?;
        LTF8::readUnsignedLTF8(reader).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                io::Error::new(error.kind(), RuntimeEOFException::new())
            } else {
                error
            }
        })
    }
    fn write(&mut self, value: i64) -> io::Result<()> {
        let writer = self.streams.writer("write(int)").map_err(|e| {
            io::Error::new(
                e.kind(),
                r#"Cannot invoke "htsjdk.samtools.cram.io.CRAMByteWriter.write(int)" because "writer" is null"#,
            )
        })?;
        LTF8::writeUnsignedLTF8(value, writer)?;
        Ok(())
    }
}
