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
    fn readFully(stream: &mut S, bytes: &mut [u8], length: i32) -> io::Result<()> {
        let mut read = 0;
        while read < length {
            // This is SeekableStream.read, not std::io::Read. Only -1
            // denotes end of input. A zero-byte read leaves the offset intact.
            let n = stream.readRange(bytes, read, length - read)?;
            if n == -1 {
                break;
            }
            read = read.wrapping_add(n);
        }
        if read != length {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("Expected to read {length} bytes, but expired stream after {read}."),
            ));
        }
        Ok(())
    }
}

impl<S: SeekableStream> IndexFileBuffer for IndexStreamBuffer<S> {
    fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        let length = i32::try_from(bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "integer overflow"))?;
        Self::readFully(&mut self.stream, bytes, length)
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
