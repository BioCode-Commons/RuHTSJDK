//! Index input on a SeekableStream. A short read consumes its available prefix.
#![allow(non_snake_case)]

use super::{seekablestream::SeekableStream, IndexFileBuffer};
use std::io;

pub struct IndexStreamBuffer<S: SeekableStream> {
    stream: S,
}

impl<S: SeekableStream> IndexStreamBuffer<S> {
    pub fn new(stream: S) -> Self {
        Self { stream }
    }
}

impl<S: SeekableStream> IndexFileBuffer for IndexStreamBuffer<S> {
    fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        let length = i32::try_from(bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "integer overflow"))?;
        let mut read = 0;
        while read < length {
            let n = self.stream.readRange(bytes, read, length - read)?;
            if n <= 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("Expected to read {length} bytes, but expired stream after {read}."),
                ));
            }
            read += n;
        }
        Ok(())
    }

    fn skipBytes(&mut self, mut count: i32) -> io::Result<()> {
        while count > 0 {
            let skipped = self.stream.skip(i64::from(count))? as i32;
            if skipped <= 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("Failed to skip {count}"),
                ));
            }
            count -= skipped;
        }
        Ok(())
    }

    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.stream.seek(position)
    }

    fn position(&self) -> io::Result<i64> {
        // The upstream implementation narrows to a signed int before returning a long.
        Ok(i64::from(self.stream.position()? as i32))
    }

    fn close(&mut self) -> io::Result<()> {
        self.stream.close()
    }
}
