//! Typed CRAM data-series I/O. The length overload is used by array
//! codecs. Scalar core codecs inherit the reference's unsupported operation.
#![allow(non_snake_case)]
use std::io;

pub trait CRAMCodec<T> {
    fn read(&mut self) -> io::Result<T>;
    fn readLength(&mut self, _length: i32) -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Not implemented.",
        ))
    }
    fn write(&mut self, value: T) -> io::Result<()>;
}
