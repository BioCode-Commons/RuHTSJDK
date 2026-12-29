//! Detect VCF or BCF and read the header from a borrowed seekable stream.
#![allow(non_snake_case)]
use crate::htsjdk::{
    samtools::{
        seekablestream::SeekableStream,
        util::{CharacterReads, GzipReader, RuntimeEOFException, RuntimeIOException},
    },
    tribble::{
        readers::{LineIteratorImpl, PositionalBufferedStream, SynchronousLineReader},
        TribbleException,
    },
    variant::{
        bcf2::{BCF2Codec, BCFVersion},
        vcf::{Stream, VCFCodec, VCFHeader, VCFIteratorBuilder},
    },
};
use java_behavior::stream_buffering::{Available, BufferedInput, BUFFER_SIZE};
use std::{
    io::{self, Read},
    sync::Arc,
};

struct Input<'a, S: ?Sized>(&'a mut S);
impl<S: SeekableStream + ?Sized> Read for Input<'_, S> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        Ok(self.0.readBuffer(bytes)?.max(0) as usize)
    }
}
impl<S: SeekableStream + ?Sized> Available for Input<'_, S> {
    fn available(&mut self) -> io::Result<usize> {
        Ok(self.0.available()?.max(0) as usize)
    }
}

/// `bufferAndDecompressIfNecessary`
fn decompressed(input: &mut (impl SeekableStream + ?Sized)) -> io::Result<Stream<'_>> {
    let mut input = BufferedInput::new(Input(input), BUFFER_SIZE)?;
    Ok(if VCFIteratorBuilder::is_gzip(&mut input)? {
        Stream(Box::new(GzipReader::new(input, None)?))
    } else {
        Stream(Box::new(input))
    })
}

pub struct VCFHeaderReader;
impl VCFHeaderReader {
    /// Reset only the signature probe. Header parsing leaves the stream at
    /// the underlying buffered read position and keeps the stream open.
    pub fn readHeaderFrom(
        input: &mut (impl SeekableStream + ?Sized),
    ) -> io::Result<Arc<VCFHeader>> {
        let start = input.position()?;
        let mut magic = [0; BCFVersion::MAGIC_HEADER_START.len()];
        decompressed(&mut *input)?
            .read_exact(&mut magic)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::UnexpectedEof {
                    io::Error::new(e.kind(), RuntimeEOFException::new())
                } else {
                    io::Error::other(RuntimeIOException::withCause(e))
                }
            })?;
        input.seek(start)?;
        if magic[0] == b'#' {
            let source = CharacterReads::new(decompressed(input)?, BUFFER_SIZE);
            let mut lines = LineIteratorImpl::new(SynchronousLineReader::new(source));
            VCFCodec::new()
                .readActualHeader(&mut lines)
                .map_err(io::Error::other)
        } else if &magic == BCFVersion::MAGIC_HEADER_START {
            let mut stream = PositionalBufferedStream::new(decompressed(input)?);
            let header = BCF2Codec::new()
                .readHeader(&mut stream)
                .map_err(io::Error::other)?;
            Ok(header.getHeaderValue().cloned().expect("BCF header"))
        } else {
            Err(io::Error::other(TribbleException::invalidHeader(&format!(
                "No VCF header found in {}",
                input.getSource().unwrap_or("null")
            ))))
        }
    }
}
