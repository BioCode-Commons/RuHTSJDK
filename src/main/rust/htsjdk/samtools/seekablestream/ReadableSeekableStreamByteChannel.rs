//! HTSJDK 5.0.0 read-only channel over a SeekableStream.
#![allow(non_snake_case)]

use super::seekable_stream::{array_len, invalid, seek_target};
use super::SeekableStream;
use std::io::{self, ErrorKind, SeekFrom};

pub struct ReadableSeekableStreamByteChannel<S> {
    stream: S,
    position: i64,
    open: bool,
}

impl<S: SeekableStream> ReadableSeekableStreamByteChannel<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            position: 0,
            open: true,
        }
    }

    /// The slice represents the remaining writable region of the Java ByteBuffer.
    pub fn read(&mut self, dst: &mut [u8]) -> io::Result<i32> {
        if !self.open {
            return Err(io::Error::new(
                ErrorKind::NotConnected,
                "ClosedChannelException",
            ));
        }
        let length = array_len(dst)?;
        let mut n = 0;
        while n < length {
            if n > 0 && self.stream.available()? <= 0 {
                break;
            }
            let count = self.stream.readRange(dst, n, (length - n).min(8192))?;
            if count <= 0 {
                if n == 0 {
                    return Ok(count);
                }
                break;
            }
            n += count;
        }
        self.position = self.position.wrapping_add(i64::from(n));
        Ok(n)
    }
    pub fn write(&self, _src: &[u8]) -> io::Result<i32> {
        Err(io::Error::new(
            ErrorKind::Unsupported,
            "NonWritableChannelException",
        ))
    }
    pub fn position(&self) -> i64 {
        self.position
    }
    /// Java position(long) setter. The channel tracks an independent cursor.
    pub fn setPosition(&mut self, position: i64) -> io::Result<&mut Self> {
        self.stream.seek(position)?;
        self.position = position;
        Ok(self)
    }
    pub fn size(&self) -> io::Result<i64> {
        self.stream.length()
    }
    pub fn truncate(&mut self, _size: i64) -> io::Result<&mut Self> {
        Err(io::Error::new(
            ErrorKind::Unsupported,
            "NonWritableChannelException",
        ))
    }
    pub fn isOpen(&self) -> bool {
        self.open
    }
    pub fn close(&mut self) -> io::Result<()> {
        if self.open {
            self.open = false;
            self.stream.close()?;
        }
        Ok(())
    }
}

impl<S: SeekableStream> io::Read for ReadableSeekableStreamByteChannel<S> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        Ok(Self::read(self, dst)?.max(0) as usize)
    }
}

impl<S: SeekableStream> io::Seek for ReadableSeekableStreamByteChannel<S> {
    fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
        let next = match target {
            SeekFrom::Start(position) => position,
            SeekFrom::Current(delta) => seek_target(self.position, delta)?,
            SeekFrom::End(delta) => seek_target(self.size()?, delta)?,
        };
        let position =
            i64::try_from(next).map_err(|_| invalid("Position exceeds Java long range"))?;
        self.setPosition(position)?;
        Ok(next)
    }
}
