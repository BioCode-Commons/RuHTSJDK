//! Read-only little-endian access to a file with its initial length as the limit.
//! Positional reads see in-place edits without copying the entire file into
//! memory. As with a fixed-size mapping, appended bytes require reopening it.
#![allow(non_snake_case)]

use super::IndexFileBuffer;
use std::fs::File;
use std::io;
#[cfg(not(unix))]
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::path::Path;

pub struct MemoryMappedFileBuffer {
    file: Option<File>,
    limit: i32,
    cursor: i32,
}

impl MemoryMappedFileBuffer {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        if length > i32::MAX as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Size exceeds Integer.MAX_VALUE",
            ));
        }
        Ok(Self {
            file: Some(file),
            limit: length as i32,
            cursor: 0,
        })
    }

    fn file(&self) -> io::Result<&File> {
        self.file
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }
}

impl IndexFileBuffer for MemoryMappedFileBuffer {
    fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        let file = self.file()?;
        if bytes.len() > (self.limit - self.cursor) as usize {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "BufferUnderflowException",
            ));
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let offset = self.cursor as u64;
        #[cfg(unix)]
        file.read_exact_at(bytes, offset)?;
        #[cfg(not(unix))]
        {
            let mut view = file;
            view.seek(SeekFrom::Start(offset))?;
            view.read_exact(bytes)?;
        }
        // A failed read, including a concurrent truncation, leaves the
        // logical position unchanged. Each attempt starts at that position.
        self.cursor += bytes.len() as i32;
        Ok(())
    }

    fn skipBytes(&mut self, count: i32) -> io::Result<()> {
        self.seek(i64::from(self.cursor.wrapping_add(count)))
    }

    fn seek(&mut self, position: i64) -> io::Result<()> {
        let position = i32::try_from(position)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "integer overflow"))?;
        self.file()?;
        let limit = self.limit;
        if position < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("newPosition < 0: ({position} < 0)"),
            ));
        }
        if position > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("newPosition > limit: ({position} > {limit})"),
            ));
        }
        self.cursor = position;
        Ok(())
    }

    fn position(&self) -> io::Result<i64> {
        self.file()?;
        Ok(i64::from(self.cursor))
    }

    fn close(&mut self) -> io::Result<()> {
        self.file = None;
        Ok(())
    }
}
