//! Read selected half-open byte ranges in the supplied order. The class
//! name retains HTSJDK's spelling, including "Steam".
#![allow(non_snake_case)]

use crate::htsjdk::samtools::{cram::io::CramInput, seekablestream::SeekableStream, Chunk};
use std::io::{self, Read, Write};
use std::vec::IntoIter;

pub struct CoordSpanInputSteam<S: SeekableStream> {
    delegate: S,
    chunks: Option<IntoIter<Chunk>>,
    current: Option<Chunk>,
    eof: bool,
}

impl<S: SeekableStream> CoordSpanInputSteam<S> {
    /// Construct from consecutive start/end pairs. As in HTSJDK, the
    /// constructor reports each accepted pair to standard error.
    pub fn new(delegate: S, coords: &[i64]) -> io::Result<Self> {
        Self::withDiagnostics(delegate, coords, crate::system_err::SystemErr)
    }

    /// Supply a writer to redirect the constructor's chunk diagnostics.
    pub fn withDiagnostics(
        delegate: S,
        coords: &[i64],
        mut diagnostics: impl Write,
    ) -> io::Result<Self> {
        let mut chunks = Vec::with_capacity(coords.len() / 2);
        for pair in coords.chunks(2) {
            let start = pair[0];
            if start > delegate.length()? {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Chunk start is passed EOF: {start}"),
                ));
            }
            let end = pair.get(1).copied().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Index {} out of bounds for length {}",
                        coords.len(),
                        coords.len()
                    ),
                )
            })?;
            let end = end.min(delegate.length()?);
            chunks.push(Chunk::new(start, end));
            // PrintStream ignores checked I/O failures on its diagnostic sink.
            let _ = writeln!(diagnostics, "Adding chunk: {start} - {end}");
        }
        let mut input = Self {
            delegate,
            chunks: Some(chunks.into_iter()),
            current: None,
            eof: false,
        };
        input.next_chunk()?;
        Ok(input)
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        if self.eof {
            return Ok(());
        }
        let chunks = self.chunks.as_mut().ok_or_else(null_pointer)?;
        if let Some(chunk) = chunks.next() {
            self.current = Some(chunk);
            self.delegate.seek(chunk.getChunkStart())
        } else {
            self.eof = true;
            Ok(())
        }
    }

    fn end(&self) -> io::Result<i64> {
        self.current
            .map(|c| c.getChunkEnd())
            .ok_or_else(null_pointer)
    }

    fn exhausted(&mut self) -> io::Result<bool> {
        self.eof = self.eof || self.delegate.eof()?;
        Ok(self.eof)
    }

    /// Java's single-byte overload advances to the next chunk on the call
    /// after its final byte. It checks the underlying EOF before advancing.
    pub fn read(&mut self) -> io::Result<i32> {
        if self.exhausted()? {
            return Ok(-1);
        }
        if self.delegate.position()? >= self.end()? {
            self.next_chunk()?;
            if self.eof {
                return Ok(-1);
            }
        }
        self.delegate.read()
    }

    pub fn readBuffer(&mut self, data: &mut [u8]) -> io::Result<i32> {
        let length = i32::try_from(data.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Buffer too large"))?;
        self.readRange(data, 0, length)
    }

    /// A bulk read never crosses a chunk boundary. At the boundary it seeks
    /// to the next start immediately, unlike the single-byte overload.
    pub fn readRange(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        if self.exhausted()? {
            return Ok(-1);
        }
        let available = self.available()?;
        if available > length {
            return self.delegate.readRange(data, offset, length);
        }
        let count = self.delegate.readRange(data, offset, available)?;
        if self.delegate.position()? >= self.end()? {
            self.next_chunk()?;
        }
        Ok(count)
    }

    pub fn available(&self) -> io::Result<i32> {
        Ok(self.end()?.wrapping_sub(self.delegate.position()?) as i32)
    }

    pub fn close(&mut self) -> io::Result<()> {
        self.delegate.close()?;
        self.chunks = None;
        Ok(())
    }
}

fn null_pointer() -> io::Error {
    io::Error::other("NullPointerException")
}

impl<S: SeekableStream> CramInput for CoordSpanInputSteam<S> {
    fn read_byte(&mut self) -> io::Result<i32> {
        self.read()
    }
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        self.readBuffer(data)
    }
    fn read_range(&mut self, data: &mut [u8], offset: i32, length: i32) -> io::Result<i32> {
        self.readRange(data, offset, length)
    }
    fn available_bytes(&self) -> io::Result<i32> {
        self.available()
    }
    fn close_input(&mut self) -> io::Result<()> {
        self.close()
    }
}

impl<S: SeekableStream> Read for CoordSpanInputSteam<S> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let length = data.len().min(i32::MAX as usize) as i32;
        loop {
            let remaining = self.chunks.as_ref().map(IntoIter::len);
            let n = self.readRange(data, 0, length)?;
            // A native reader should not signal EOF after a zero-length
            // chunk when the Java call has already sought to another chunk.
            if n != 0 || self.chunks.as_ref().map(IntoIter::len) == remaining {
                return Ok(n.max(0) as usize);
            }
        }
    }
}
