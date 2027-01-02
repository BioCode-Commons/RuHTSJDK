//! Select the index reader using HTSJDK's distinct file and stream probes.
#![allow(non_snake_case)]

use super::{
    cram::io::InputStreamUtils,
    seekablestream::{SeekablePathStream, SeekableStream},
    util::{BlockCompressedInputStream, RuntimeIOException},
    CompressedIndexFileBuffer, IndexFileBuffer, IndexStreamBuffer, MemoryMappedFileBuffer,
    RandomAccessFileBuffer,
};
use flate2::bufread::GzDecoder;
use std::{
    io::{self, BufReader, Read},
    path::Path,
};

pub struct IndexFileBufferFactory;

impl IndexFileBufferFactory {
    /// Files are identified by their BGZF header, regardless of extension.
    /// The memory-mapping option is used only for uncompressed inputs.
    pub(crate) fn getBuffer(
        path: impl AsRef<Path>,
        enable_memory_mapping: bool,
    ) -> io::Result<Box<dyn IndexFileBuffer>> {
        let path = path.as_ref();
        let compressed = file_is_bgzf(path).map_err(|error| {
            let message = match error.kind() {
                io::ErrorKind::NotFound => {
                    format!("java.nio.file.NoSuchFileException: {}", path.display())
                }
                io::ErrorKind::PermissionDenied => {
                    format!("java.nio.file.AccessDeniedException: {}", path.display())
                }
                _ => format!("java.io.IOException: {error}"),
            };
            io::Error::new(
                error.kind(),
                RuntimeIOException::withMessageAndCause(message, error),
            )
        })?;
        if compressed {
            Ok(Box::new(CompressedIndexFileBuffer::new(path)?))
        } else if enable_memory_mapping {
            Ok(Box::new(MemoryMappedFileBuffer::new(path)?))
        } else {
            Ok(Box::new(RandomAccessFileBuffer::new(path)?))
        }
    }

    /// Seekable streams are marked, probed with a gzip decoder, then reset.
    /// A readable ordinary gzip member also selects the BGZF reader, as in
    /// IOUtil.isGZIPInputStream.
    pub(crate) fn getBufferFromSeekable<'a>(
        mut stream: impl SeekableStream + 'a,
    ) -> io::Result<Box<dyn IndexFileBuffer + 'a>> {
        if !stream.markSupported() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "isGZIPInputStream() : Cannot test a stream that doesn't support marking.",
            ));
        }
        stream.mark(8000)?;
        let compressed = {
            let reader = BufReader::with_capacity(512, Probe(&mut stream));
            // A successfully decoded empty member also counts as gzip.
            GzDecoder::new(reader).read(&mut [0]).is_ok()
        };
        stream
            .reset()
            .map_err(|_| io::Error::other("isGZIPInputStream(): Could not reset stream."))?;
        if compressed {
            Ok(Box::new(CompressedIndexFileBuffer::fromSeekable(stream)))
        } else {
            Ok(Box::new(IndexStreamBuffer::new(stream)))
        }
    }
}

fn file_is_bgzf(path: &Path) -> io::Result<bool> {
    let mut file = SeekablePathStream::new(path)?;
    let compressed =
        BlockCompressedInputStream::isValidFile(&mut InputStreamUtils::fromSeekable(&mut file))?;
    file.close()?;
    Ok(compressed)
}

/// SeekableStream supports user-provided backends that do not implement Read.
struct Probe<'a>(&'a mut dyn SeekableStream);

impl Read for Probe<'_> {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let n = dst.len().min(i32::MAX as usize) as i32;
        if n == 0 {
            return Ok(0);
        }
        Ok(self.0.readRange(dst, 0, n)?.max(0) as usize)
    }
}
