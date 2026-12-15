//! Hybrid array codec. The length codec can share the core block with
//! other fields, while the array codec reads and writes the payload.
#![allow(non_snake_case)]
use super::CRAMCodec;
use std::io::{self, ErrorKind};

pub struct ByteArrayLenCodec<L, B> {
    lengths: L,
    bytes: B,
}
impl<L: CRAMCodec<i32>, B: CRAMCodec<Vec<u8>>> ByteArrayLenCodec<L, B> {
    pub fn new(lengths: L, bytes: B) -> Self {
        Self { lengths, bytes }
    }
}
impl<L: CRAMCodec<i32>, B: CRAMCodec<Vec<u8>>> CRAMCodec<Vec<u8>> for ByteArrayLenCodec<L, B> {
    fn read(&mut self) -> io::Result<Vec<u8>> {
        let n = self.lengths.read()?;
        self.bytes.readLength(n)
    }
    fn write(&mut self, value: Vec<u8>) -> io::Result<()> {
        let n = i32::try_from(value.len()).map_err(|_| {
            io::Error::new(ErrorKind::InvalidInput, "Input exceeds Java array length")
        })?;
        self.lengths.write(n)?;
        self.bytes.write(value)
    }
}
