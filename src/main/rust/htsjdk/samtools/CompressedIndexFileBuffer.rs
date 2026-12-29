//! Little-endian index access over BGZF, including compressed CSI files.
//! Positions and seeks use virtual offsets. Skips count decompressed bytes.
#![allow(non_snake_case)]

use super::{
    cram::io::CramInput,
    seekablestream::SeekableStream,
    util::{BinaryCodec, BlockCompressedInputStream, LocationAware, RuntimeIOException},
    FileTruncatedException, IndexFileBuffer,
};
use std::{io, path::Path};

pub struct CompressedIndexFileBuffer<'a> {
    stream: BlockCompressedInputStream<'a>,
}

impl<'a> CompressedIndexFileBuffer<'a> {
    /// File constructor.
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        let stream = BlockCompressedInputStream::fromFile(path).map_err(|error| {
            let reason = match error.kind() {
                io::ErrorKind::NotFound => "No such file or directory",
                io::ErrorKind::PermissionDenied => "Permission denied",
                _ => return failure("Construction", error),
            };
            let message = format!(
                "Construction error of CSI compressed stream: java.io.FileNotFoundException: {} ({reason})",
                path.display()
            );
            io::Error::new(error.kind(), RuntimeIOException::withMessage(message))
        })?;
        Ok(Self { stream })
    }

    pub fn fromSeekable(stream: impl SeekableStream + 'a) -> Self {
        Self {
            stream: BlockCompressedInputStream::fromSeekable(stream),
        }
    }
}

/// HTSJDK wraps checked exceptions only. A cut index ends in an unchecked one.
fn failure(operation: &str, error: io::Error) -> io::Error {
    let cause = error.get_ref();
    if cause.is_some_and(|e| e.is::<FileTruncatedException>()) {
        return error;
    }
    let message =
        format!("{operation} error in CSI compressed stream: java.io.IOException: {error}");
    io::Error::new(error.kind(), RuntimeIOException::withMessage(message))
}

impl IndexFileBuffer for CompressedIndexFileBuffer<'_> {
    fn readBytes(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        // Borrow the same stream for each codec operation. IndexFileBuffer's
        // default integer reads assemble the same little-endian byte ranges.
        BinaryCodec::fromCramInput(&mut self.stream).readBytes(bytes)
    }

    fn skipBytes(&mut self, count: i32) -> io::Result<()> {
        // InputStream.skip can return a short count at EOF. HTSJDK ignores it.
        self.stream
            .skip_bytes(i64::from(count))
            .map(|_| ())
            .map_err(|e| failure("Skip", e))
    }

    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.stream.seek(position).map_err(|e| failure("Seek", e))
    }

    fn position(&self) -> io::Result<i64> {
        LocationAware::tryPosition(&self.stream)
    }

    fn close(&mut self) -> io::Result<()> {
        self.stream.close().map_err(|e| failure("Close", e))
    }
}
