//! HTSJDK's 4 KiB paged BAM index reader. The integer fast path assumes
//! complete, four-byte-aligned fields. Use readBytes for checked bulk reads.
#![allow(non_snake_case)]

use super::IndexFileBuffer;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const PAGE_SIZE: usize = 4096;
const OFFSET_MASK: i32 = PAGE_SIZE as i32 - 1;

pub struct RandomAccessFileBuffer {
    path: PathBuf,
    file: Option<File>,
    length: i32,
    pointer: i64,
    page: Option<i32>,
    buffer: [u8; PAGE_SIZE],
}

impl RandomAccessFileBuffer {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let file = File::open(path)?;
        let length = file.metadata()?.len();
        let length = i32::try_from(length).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("BAM index file {} is too large: {length}", path.display()),
            )
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            file: Some(file),
            length,
            pointer: 0,
            page: None,
            buffer: [0; PAGE_SIZE],
        })
    }

    fn loadPage(&mut self) -> io::Result<usize> {
        let page = (self.pointer as i32) & !OFFSET_MASK;
        let offset = ((self.pointer as i32) & OFFSET_MASK) as usize;
        if self.page == Some(page) {
            return Ok(offset);
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?;
        let path = &self.path;
        let failure = |e: io::Error| {
            io::Error::new(
                e.kind(),
                format!("Exception reading BAM index file {}: {e}", path.display()),
            )
        };
        if page < 0 {
            return Err(failure(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Negative seek offset",
            )));
        }
        let count = usize::try_from(self.length - page)
            .map_err(|_| io::Error::new(io::ErrorKind::UnexpectedEof, "IndexOutOfBoundsException"))?
            .min(PAGE_SIZE);
        file.seek(SeekFrom::Start(page as u64)).map_err(failure)?;
        // A short final page leaves the unused tail untouched, as in RandomAccessFile.
        file.read_exact(&mut self.buffer[..count])
            .map_err(failure)?;
        self.page = Some(page);
        Ok(offset)
    }
}

impl IndexFileBuffer for RandomAccessFileBuffer {
    fn readBytes(&mut self, mut bytes: &mut [u8]) -> io::Result<()> {
        if self.pointer.wrapping_add(bytes.len() as i64) > i64::from(self.length) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "Attempt to read past end of BAM index file (file is truncated?): {}",
                    self.path.display()
                ),
            ));
        }
        while !bytes.is_empty() {
            let offset = self.loadPage()?;
            let n = bytes.len().min(PAGE_SIZE - offset);
            bytes[..n].copy_from_slice(&self.buffer[offset..offset + n]);
            self.pointer = self.pointer.wrapping_add(n as i64);
            bytes = &mut bytes[n..];
        }
        Ok(())
    }

    fn readInteger(&mut self) -> io::Result<i32> {
        let offset = self.loadPage()?;
        self.pointer = self.pointer.wrapping_add(4);
        let word = self.buffer.get(offset..offset + 4).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Index 4096 out of bounds for length 4096",
            )
        })?;
        let mut bytes = [0; 4];
        bytes.copy_from_slice(word);
        Ok(i32::from_le_bytes(bytes))
    }

    fn readLong(&mut self) -> io::Result<i64> {
        // A long can begin in the last four bytes of one page.
        let lower = i64::from(self.readInteger()? as u32);
        let upper = i64::from(self.readInteger()?);
        Ok((upper << 32) | lower)
    }

    fn skipBytes(&mut self, count: i32) -> io::Result<()> {
        self.pointer = self.pointer.wrapping_add(i64::from(count));
        Ok(())
    }

    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.pointer = position;
        Ok(())
    }

    fn position(&self) -> io::Result<i64> {
        Ok(self.pointer)
    }

    fn close(&mut self) -> io::Result<()> {
        self.pointer = 0;
        self.page = None;
        self.file = None;
        Ok(())
    }
}
