//! HTSJDK 5.0.0 byte-buffer-backed input. Closing rewinds the buffer.
#![allow(non_snake_case)]
use super::seekable_stream::{impl_seekable_io, invalid, range};
use super::SeekableStream;
use std::io;

pub struct SeekableMemoryStream<T = Vec<u8>> {
    bytes: T,
    position: usize,
    source: Option<String>,
    mark: Option<i64>,
}

impl<T: AsRef<[u8]>> SeekableMemoryStream<T> {
    pub fn new<'a>(data: T, source: impl Into<Option<&'a str>>) -> Self {
        Self {
            bytes: data,
            position: 0,
            source: source.into().map(str::to_owned),
            mark: None,
        }
    }

    pub fn fromNullable<'a>(
        data: Option<T>,
        source: impl Into<Option<&'a str>>,
    ) -> io::Result<Self> {
        Ok(Self::new(
            data.ok_or_else(|| invalid("NullPointerException"))?,
            source,
        ))
    }
}

impl<T: AsRef<[u8]>> SeekableStream for SeekableMemoryStream<T> {
    fn length(&self) -> io::Result<i64> {
        Ok(self.bytes.as_ref().len() as i64)
    }
    fn position(&self) -> io::Result<i64> {
        Ok(self.position as i64)
    }
    fn eof(&self) -> io::Result<bool> {
        Ok(self.position == self.bytes.as_ref().len())
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn getSource(&self) -> Option<&str> {
        self.source.as_deref()
    }

    fn seek(&mut self, position: i64) -> io::Result<()> {
        // ByteBuffer.position receives an explicit Java narrowing cast.
        let pos = position as i32;
        let limit = self.bytes.as_ref().len();
        if pos as i64 > limit as i64 {
            return Err(invalid(format!("newPosition > limit: ({pos} > {limit})")));
        }
        if pos < 0 {
            return Err(invalid(format!("newPosition < 0: ({pos} < 0)")));
        }
        self.position = pos as usize;
        Ok(())
    }

    fn skip(&mut self, count: i64) -> io::Result<i64> {
        // InputStream.skip reads and discards up to count bytes. The buffer
        // is already in memory, so advance by the same amount without copying.
        if count <= 0 {
            return Ok(0);
        }
        let remaining = self.bytes.as_ref().len() - self.position;
        let skipped = count.min(remaining as i64);
        self.position += skipped as usize;
        Ok(skipped)
    }

    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        let source = self.bytes.as_ref();
        let n = i64::from(length).min((source.len() - self.position) as i64) as i32;
        // This implementation checks remaining bytes before the destination.
        if n < 1 {
            return Ok(-1);
        }
        let output = range(buffer, offset, n)?;
        output.copy_from_slice(&source[self.position..self.position + n as usize]);
        self.position += n as usize;
        Ok(n)
    }

    fn close(&mut self) -> io::Result<()> {
        self.position = 0;
        Ok(())
    }
}

impl_seekable_io!(SeekableMemoryStream<T>, <T: AsRef<[u8]>>);
