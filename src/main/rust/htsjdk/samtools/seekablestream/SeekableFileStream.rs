/*
 * Copyright (c) 2007-2009 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Native Rust adaptation of the HTSJDK 5.0.0 local random-access file stream.
#![allow(non_snake_case)]
use super::seekable_stream::{
    array_len, impl_seekable_io, invalid, range, read_file, seek_target, Handle, Registry,
};
use super::SeekableStream;
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom};
use std::path::{Path, PathBuf};

static FILES: Registry<File> = Registry::new();

// RandomAccessFile and a path channel have different closed-read
// diagnostics in Java. Keep this marker private so direct Rust users retain
// the same I/O kind and text, without comparing foreign error strings.
#[derive(Debug)]
struct ClosedFileRead;

impl std::fmt::Display for ClosedFileRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClosedChannelException")
    }
}
impl std::error::Error for ClosedFileRead {}
fn closed_file_read() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, ClosedFileRead)
}

pub struct SeekableFileStream {
    path: PathBuf,
    source: String,
    file: Handle<File>,
    mark: Option<i64>,
}

impl SeekableFileStream {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_owned();
        let file = File::open(&path)?;
        let source = std::env::current_dir()?
            .join(&path)
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            path,
            source,
            file: FILES.open(file),
            mark: None,
        })
    }

    pub(crate) fn is_closed_read(error: &io::Error) -> bool {
        error.get_ref().is_some_and(|e| e.is::<ClosedFileRead>())
    }
    pub fn closeAllInstances() {
        FILES.close_all();
    }
}

impl SeekableStream for SeekableFileStream {
    fn getSource(&self) -> Option<&str> {
        Some(&self.source)
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn length(&self) -> io::Result<i64> {
        // File.length() refers to the pathname, even after the handle closes.
        Ok(fs::metadata(&self.path).map_or(0, |m| m.len() as i64))
    }
    fn position(&self) -> io::Result<i64> {
        self.file
            .with_closed(|file| Ok(file.stream_position()? as i64), closed_file_read)
    }
    fn eof(&self) -> io::Result<bool> {
        // EOF is equality here. A seek beyond EOF is legal and distinct.
        // A short buffered read calls available(), which checks EOF
        // and position before attempting to refill from the delegate.
        self.file.with_closed(
            |file| Ok(file.metadata()?.len() == file.stream_position()?),
            closed_file_read,
        )
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        if position < 0 {
            return Err(invalid("Negative seek offset"));
        }
        self.file
            .with(|file| file.seek(SeekFrom::Start(position as u64)).map(|_| ()))
    }
    fn skip(&mut self, count: i64) -> io::Result<i64> {
        self.file.with(|file| {
            let start = file.stream_position()? as i64;
            let end = file.seek(SeekFrom::Start(seek_target(start, count)?))?;
            Ok((end as i64).wrapping_sub(start))
        })
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        if length < 0 {
            return Err(invalid("IndexOutOfBoundsException"));
        }
        if length == 0 {
            return Ok(0);
        }
        let output = range(buffer, offset, length)?;
        self.file
            .with_closed(|file| read_file(file, output, true), closed_file_read)
    }
    /// The single-array overload delegates to one RandomAccessFile read.
    fn readBuffer(&mut self, buffer: &mut [u8]) -> io::Result<i32> {
        array_len(buffer)?;
        self.file
            .with_closed(|file| read_file(file, buffer, false), closed_file_read)
    }
    fn close(&mut self) -> io::Result<()> {
        self.file.close();
        Ok(())
    }
}
impl_seekable_io!(SeekableFileStream,);
