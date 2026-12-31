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
    // A reader created by AbstractBAMFileIndex holds a second strong
    // reference only while it scans metadata. Direct reads stay live.
    #[cfg(unix)]
    pub(super) metadata_scan: std::sync::Arc<()>,
    #[cfg(unix)]
    window: Vec<u8>,
    #[cfg(unix)]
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
            #[cfg(unix)]
            metadata_scan: std::sync::Arc::new(()),
            #[cfg(unix)]
            window: Vec::new(),
            #[cfg(unix)]
            window_start: 0,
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
        if matches!(bytes.len(), 4 | 8)
            && self.cursor >= 8
            && std::sync::Arc::strong_count(&self.metadata_scan) > 1
        {
            let pos = (self.cursor - self.window_start) as usize;
            if let Some(slice) = self.window.get(pos..).and_then(|r| r.get(..bytes.len())) {
                bytes.copy_from_slice(slice);
            } else {
                // Read ahead only as far as the initial file limit. Report
                // errors only for bytes requested by the original parser.
                let size = ((self.limit - self.cursor) as usize).min(32 * 1024);
                let mut window = std::mem::take(&mut self.window);
                window.resize(size, 0);
                let file = self.file()?;
                let count = file.read_at(&mut window, offset).unwrap_or(0);
                if count < bytes.len() {
                    file.read_exact_at(bytes, offset)?;
                } else {
                    window.truncate(count);
                    bytes.copy_from_slice(&window[..bytes.len()]);
                    self.window = window;
                    self.window_start = self.cursor;
                }
            }
        } else {
            file.read_exact_at(bytes, offset)?;
        }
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
        // Skipping a bin is part of a sequential scan, unlike seeking
        // to a new reference or starting a fresh metadata request.
        #[cfg(unix)]
        let start = self.window_start;
        self.seek(i64::from(self.cursor.wrapping_add(count)))?;
        #[cfg(unix)]
        {
            self.window_start = start;
        }
        Ok(())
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
        #[cfg(unix)]
        {
            self.window_start = self.limit;
        }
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
