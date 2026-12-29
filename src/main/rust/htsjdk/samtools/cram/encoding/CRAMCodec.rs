//! Typed CRAM data-series I/O. The length overload is used by array
//! codecs. Scalar core codecs inherit the reference's unsupported operation.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::thrown;
use std::io;

pub trait CRAMCodec<T> {
    fn read(&mut self) -> io::Result<T>;
    fn readLength(&mut self, _length: i32) -> io::Result<T> {
        Err(thrown::runtime(
            io::ErrorKind::Unsupported,
            "Not implemented.",
        ))
    }
    fn write(&mut self, value: T) -> io::Result<()>;

    // Equivalence: EQH-CRAM-SERIES
    /// `read` or `readLength`, which can use the storage of `spare` for the value.
    fn readReusing(&mut self, length: Option<i32>, spare: T) -> io::Result<T> {
        drop(spare);
        match length {
            Some(length) => self.readLength(length),
            None => self.read(),
        }
    }
}
