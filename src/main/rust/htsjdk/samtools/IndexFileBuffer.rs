//! Common little-endian operations on index files and seekable streams.
//! Implementations retain their own seek, skip, and short-read behavior.
#![allow(non_snake_case)]

use std::io;

pub trait IndexFileBuffer {
    fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<()>;

    fn readInteger(&mut self) -> io::Result<i32> {
        let mut bytes = [0; 4];
        self.readBytes(&mut bytes)?;
        Ok(i32::from_le_bytes(bytes))
    }

    fn readLong(&mut self) -> io::Result<i64> {
        let mut bytes = [0; 8];
        self.readBytes(&mut bytes)?;
        Ok(i64::from_le_bytes(bytes))
    }

    fn skipBytes(&mut self, count: i32) -> io::Result<()>;
    fn seek(&mut self, position: i64) -> io::Result<()>;
    fn position(&self) -> io::Result<i64>;
    fn close(&mut self) -> io::Result<()>;
}
