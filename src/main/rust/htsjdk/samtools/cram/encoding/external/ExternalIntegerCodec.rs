//! An external integer uses the ITF8 stream form, including its short-read behavior.
#![allow(non_snake_case)]
use super::super::CRAMCodec;
use super::ExternalCodec;
use crate::htsjdk::samtools::cram::io::{CRAMByteReader, CRAMByteWriter, ITF8};
use crate::htsjdk::samtools::util::RuntimeEOFException;
use std::io;

pub struct ExternalIntegerCodec<'a, T = Vec<u8>> {
    streams: ExternalCodec<'a, T>,
}
impl<'a> ExternalIntegerCodec<'a> {
    pub fn new(
        input: Option<&'a mut CRAMByteReader>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self::withBuffer(input, output)
    }
}
impl<'a, T: AsRef<[u8]>> ExternalIntegerCodec<'a, T> {
    pub(crate) fn withBuffer(
        input: Option<&'a mut CRAMByteReader<T>>,
        output: Option<&'a mut CRAMByteWriter>,
    ) -> Self {
        Self {
            streams: ExternalCodec::withBuffer(input, output),
        }
    }
}
impl<T: AsRef<[u8]>> CRAMCodec<i32> for ExternalIntegerCodec<'_, T> {
    fn read(&mut self) -> io::Result<i32> {
        // A null stream is diagnosed inside the static reader or writer helper.
        let reader = self.streams.reader("read()").map_err(|e| {
            io::Error::new(
                e.kind(),
                r#"Cannot invoke "htsjdk.samtools.cram.io.CRAMByteReader.read()" because "reader" is null"#,
            )
        })?;
        ITF8::readUnsignedITF8(reader).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                io::Error::new(error.kind(), RuntimeEOFException::new())
            } else {
                error
            }
        })
    }
    fn write(&mut self, value: i32) -> io::Result<()> {
        let writer = self.streams.writer("write(int)").map_err(|e| {
            io::Error::new(
                e.kind(),
                r#"Cannot invoke "htsjdk.samtools.cram.io.CRAMByteWriter.write(int)" because "writer" is null"#,
            )
        })?;
        ITF8::writeUnsignedITF8(value, writer)?;
        Ok(())
    }
}
