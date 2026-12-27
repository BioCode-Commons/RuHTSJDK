//! Examine marked input streams without consuming the inspected prefix.
//! CRAMByteReader and InputStreamUtils::fromSeekable support mark and reset.
#![allow(non_snake_case)]

use super::{
    cram::{io::CramInput, structure::CramHeader},
    seekablestream::SeekableStream,
    util::{BlockCompressedInputStream, BlockCompressedStreamConstants, FileExtensions},
    BAMFileConstants,
};
use flate2::bufread::GzDecoder;
use std::io::{self, BufReader, Read};

#[derive(Clone, Copy, Debug, Default)]
pub struct SamStreams;

impl SamStreams {
    pub const fn new() -> Self {
        Self
    }

    pub fn isCRAMFile(stream: &mut (impl CramInput + ?Sized)) -> io::Result<bool> {
        let mut prefix = [0; CramHeader::MAGIC.len()];
        read_prefix(stream, &mut prefix)?;
        Ok(prefix == CramHeader::MAGIC)
    }

    pub fn isBAMFile(stream: &mut (impl CramInput + ?Sized)) -> io::Result<bool> {
        if !BlockCompressedInputStream::isValidFile(stream)? {
            return Ok(false);
        }
        // The upstream decoder receives a fixed-size zero-padded window.
        let mut compressed = vec![0; BlockCompressedStreamConstants::MAX_COMPRESSED_BLOCK_SIZE];
        read_prefix(stream, &mut compressed)?;
        let mut bgzf = BlockCompressedInputStream::new(compressed.as_slice());
        let mut prefix = [0; BAMFileConstants::BAM_MAGIC.len()];
        // A short positive read at an empty member is not EOF. Use the
        // same loop for the decoded magic and the compressed window.
        let n = read_bytes(&mut bgzf, &mut prefix)?;
        bgzf.close()?;
        Ok(n == prefix.len() as i32 && prefix == BAMFileConstants::BAM_MAGIC)
    }

    /// Deprecated in HTSJDK in favor of IOUtil.isGZIPInputStream. A valid
    /// header alone is insufficient. The decoder attempts a one-byte read.
    pub fn isGzippedSAMFile(stream: &mut (impl CramInput + ?Sized)) -> io::Result<bool> {
        if !stream.mark_supported() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "isGZIPInputStream() : Cannot test a stream that doesn't support marking.",
            ));
        }
        stream.mark_input(8000)?;
        let valid = {
            let input = BufReader::with_capacity(512, StreamReader(&mut *stream));
            GzDecoder::new(input).read(&mut [0]).is_ok()
        };
        stream
            .reset_input()
            .map_err(|_| io::Error::other("isGZIPInputStream(): Could not reset stream."))?;
        Ok(valid)
    }

    pub fn sourceLikeBam(stream: &(impl SeekableStream + ?Sized)) -> bool {
        stream
            .getSource()
            .is_none_or(|s| matches_source(s, FileExtensions::BAM))
    }

    pub fn sourceLikeCram(stream: &(impl SeekableStream + ?Sized)) -> bool {
        stream
            .getSource()
            .is_some_and(|s| matches_source(s, FileExtensions::CRAM))
    }
}

fn read_prefix(stream: &mut (impl CramInput + ?Sized), buffer: &mut [u8]) -> io::Result<()> {
    stream.mark_input(buffer.len() as i32)?;
    read_bytes(stream, buffer)?;
    stream.reset_input()
}

fn read_bytes(stream: &mut (impl CramInput + ?Sized), buffer: &mut [u8]) -> io::Result<i32> {
    let length = buffer.len() as i32;
    let mut offset = 0;
    while offset < length {
        let count = stream.read_range(buffer, offset, length - offset)?;
        if count <= 0 {
            break;
        }
        offset += count;
    }
    Ok(offset)
}

struct StreamReader<'a, S: ?Sized>(&'a mut S);
impl<S: CramInput + ?Sized> Read for StreamReader<'_, S> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read_range(bytes, 0, bytes.len() as i32)?;
        Ok(n.max(0) as usize)
    }
}

fn matches_source(source: &str, extension: &str) -> bool {
    let source = source.to_ascii_lowercase();
    let matches = |s: &str| {
        s.ends_with(extension)
            || s.match_indices(extension).any(|(pos, _)| {
                let suffix = &s[pos + extension.len()..];
                suffix.starts_with(['?', '&']) || suffix.starts_with("%26")
            })
    };
    if let Some((scheme, rest)) = source.split_once(':') {
        if matches!(scheme, "file" | "http" | "https" | "ftp" | "jar" | "jrt") {
            let rest = rest.split('#').next().unwrap_or_default();
            let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
            let path = if let Some(authority) = path.strip_prefix("//") {
                authority.find('/').map_or("", |i| &authority[i..])
            } else {
                path
            };
            return path.ends_with(extension) || matches(query);
        }
    }
    matches(&source)
}

#[cfg(test)]
mod tests {
    use super::SamStreams;
    use crate::htsjdk::samtools::{
        cram::io::CRAMByteReader,
        util::{BlockCompressedOutputStream, BlockCompressedStreamConstants},
        BAMFileConstants,
    };

    fn part(bytes: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        {
            let mut output = BlockCompressedOutputStream::new(&mut data, None).unwrap();
            output.write(bytes).unwrap();
            output.close().unwrap();
        }
        data
    }

    #[test]
    fn split_bam_magic_respects_short_reads_and_reset() {
        let magic = BAMFileConstants::BAM_MAGIC;
        for split in 1..magic.len() {
            let first = part(&magic[..split]);
            let second = part(&magic[split..]);
            let mut bytes = first.clone();
            bytes.extend_from_slice(&second);
            let mut input = CRAMByteReader::new(&bytes);
            assert!(SamStreams::isBAMFile(&mut input).unwrap());
            assert!(SamStreams::isBAMFile(&mut input).unwrap());

            // Two empty members in a row make the next read return -1.
            let mut twice = first;
            twice.extend_from_slice(&BlockCompressedStreamConstants::EMPTY_GZIP_BLOCK);
            twice.extend_from_slice(&second);
            assert!(!SamStreams::isBAMFile(&mut CRAMByteReader::new(&twice)).unwrap());
        }
    }
}
