//! Detect VCF or BCF and read the header from a borrowed seekable stream.
#![allow(non_snake_case)]
use crate::htsjdk::{
    samtools::{
        seekablestream::SeekableStream,
        util::{RuntimeEOFException, RuntimeIOException},
    },
    tribble::{
        readers::{LineIteratorImpl, PositionalBufferedStream, SynchronousLineReader},
        TribbleException,
    },
    variant::{
        bcf2::{BCF2Codec, BCFVersion},
        vcf::{VCFCodec, VCFHeader, VCFIteratorBuilder},
    },
};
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

// BufferedInputStream.read fills the remainder of a positional read from
// the available raw file after returning its buffered prefix. A gzip stream
// may return after one decompressed chunk.
struct FillBlock<R> {
    input: R,
    compressed: bool,
}
impl<R: Read> Read for FillBlock<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let mut n = self.input.read(bytes)?;
        if !self.compressed {
            while n < bytes.len() {
                let count = self.input.read(&mut bytes[n..])?;
                if count == 0 {
                    break;
                }
                n += count;
            }
        }
        Ok(n)
    }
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
        VCFIteratorBuilder::decompressed(Input(&mut *input), 8192)?
            .0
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
            let (source, _) = VCFIteratorBuilder::decompressed(Input(input), 8192)?;
            let mut lines = LineIteratorImpl::new(SynchronousLineReader::new(source));
            VCFCodec::new()
                .readActualHeader(&mut lines)
                .map_err(io::Error::other)
        } else if &magic == BCFVersion::MAGIC_HEADER_START {
            let (source, compressed) = VCFIteratorBuilder::decompressed(Input(input), 8192)?;
            let source = FillBlock {
                input: source,
                compressed,
            };
            let mut stream = PositionalBufferedStream::new(source);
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
