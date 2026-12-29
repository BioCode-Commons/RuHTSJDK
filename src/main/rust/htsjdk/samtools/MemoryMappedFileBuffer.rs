//! Read-only little-endian access to a file with its initial length as the limit.
//! The file is not copied into memory as a whole. In-place edits are seen, except in the
//! window that is held. As with a fixed-size mapping, appended bytes require reopening it.
#![allow(non_snake_case)]

use super::IndexFileBuffer;
use std::fs::File;
use std::io;
#[cfg(not(unix))]
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::path::Path;

/// Large enough that a walk over the bins of a sequence needs few reads, small enough for a
/// single query on a large index.
const WINDOW: usize = 1 << 16;

// Equivalence: EQH-INDEX-WINDOW
/// The file is read through a window instead of being mapped. A read outside the window moves it
/// to the cursor. If the bytes cannot be had that way, the read goes to the file directly, so that
/// a file which became shorter gives its error at the same position as without a window.
pub struct MemoryMappedFileBuffer {
    file: Option<File>,
    limit: i32,
    cursor: i32,
    window: Vec<u8>,
    window_start: i32,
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
            window: Vec::new(),
            window_start: 0,
        })
    }

    /// The bytes at the cursor, if they lie in the window.
    fn windowed(&self, length: usize) -> Option<&[u8]> {
        let start = usize::try_from(self.cursor.checked_sub(self.window_start)?).ok()?;
        self.window.get(start..start.checked_add(length)?)
    }

    #[cold]
    fn move_window(&mut self) {
        self.window.clear();
        self.window_start = self.cursor;
        let Some(file) = &self.file else {
            return;
        };
        let length = WINDOW.min((self.limit - self.cursor) as usize);
        self.window.resize(length, 0);
        if read_at(file, &mut self.window, self.cursor as u64).is_err() {
            self.window.clear();
        }
    }

    fn file(&self) -> io::Result<&File> {
        self.file
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))
    }
}

fn read_at(file: &File, bytes: &mut [u8], offset: u64) -> io::Result<()> {
    #[cfg(unix)]
    return file.read_exact_at(bytes, offset);
    #[cfg(not(unix))]
    {
        let mut view = file;
        view.seek(SeekFrom::Start(offset))?;
        view.read_exact(bytes)
    }
}

impl IndexFileBuffer for MemoryMappedFileBuffer {
    fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        self.file()?;
        if bytes.len() > (self.limit - self.cursor) as usize {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "BufferUnderflowException",
            ));
        }
        if bytes.is_empty() {
            return Ok(());
        }
        if self.windowed(bytes.len()).is_none() && bytes.len() <= WINDOW {
            self.move_window();
        }
        match self.windowed(bytes.len()) {
            Some(found) => bytes.copy_from_slice(found),
            None => read_at(self.file()?, bytes, self.cursor as u64)?,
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
        self.window = Vec::new();
        Ok(())
    }
}
