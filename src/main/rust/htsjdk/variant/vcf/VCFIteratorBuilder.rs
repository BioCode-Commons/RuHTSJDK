/*
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Sniff and read plain or gzip-compressed VCF and BCF streams, including
//! concatenated gzip members. No seek or filename extension is required.
#![allow(non_snake_case)]
use super::{VCFCodec, VCFCodecError, VCFHeader, VCFIterator};
use crate::htsjdk::{
    samtools::{
        seekablestream::SeekablePathStream,
        util::{CloseableIterator, IOUtil, IteratorError},
    },
    tribble::{
        readers::{LineIteratorImpl, PositionalBufferedStream, SynchronousLineReader},
        util::ParsingUtils,
    },
    variant::{
        bcf2::{BCF2Codec, BCFVersion},
        variantcontext::VariantContext,
    },
};
use flate2::read::MultiGzDecoder;
use std::{
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek},
    path::Path,
    sync::Arc,
};

type Input<'a> = Box<dyn Read + 'a>;
type Lines<'a> = LineIteratorImpl<SynchronousLineReader<Input<'a>>>;

#[derive(Default, Clone, Copy, Debug)]
pub struct VCFIteratorBuilder;
impl VCFIteratorBuilder {
    pub const fn new() -> Self {
        Self
    }
    pub fn open<'a>(&self, input: impl Read + 'a) -> io::Result<Box<dyn VCFIterator + 'a>> {
        let size = BCF2Codec::SIZEOF_BCF_HEADER.max(IOUtil::GZIP_HEADER_READ_LENGTH);
        let (mut input, _) = Self::decompressed(input, size as usize)?;
        let mut signature = Vec::with_capacity(BCF2Codec::SIZEOF_BCF_HEADER as usize);
        input
            .by_ref()
            .take(BCF2Codec::SIZEOF_BCF_HEADER as u64)
            .read_to_end(&mut signature)?;
        let binary = BCFVersion::readBCFVersion(&mut signature.as_slice())?.is_some();
        let stream: Input<'a> = Box::new(Cursor::new(signature).chain(input));
        let (reader, header) = if binary {
            let mut codec = BCF2Codec::new();
            let mut input = PositionalBufferedStream::new(stream);
            let header = codec
                .readHeader(&mut input)
                .map_err(io::Error::other)?
                .getHeaderValue()
                .cloned()
                .expect("BCF header");
            (Source::Binary(Box::new(codec), input), header)
        } else {
            let mut codec = VCFCodec::new();
            let mut lines = LineIteratorImpl::new(SynchronousLineReader::new(stream));
            let header = codec
                .readActualHeader(&mut lines)
                .map_err(io::Error::other)?;
            (Source::Text(Box::new(codec), lines), header)
        };
        Ok(Box::new(Records {
            reader,
            header,
            started: false,
            next: None,
            pending_error: None,
            failed: false,
        }))
    }
    pub fn openOptional<'a, R: Read + 'a>(
        &self,
        input: Option<R>,
    ) -> io::Result<Box<dyn VCFIterator + 'a>> {
        self.open(input.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                VCFCodecError::new("java.lang.IllegalArgumentException", "input stream is null"),
            )
        })?)
    }
    pub fn openPath(&self, path: impl AsRef<Path>) -> io::Result<Box<dyn VCFIterator>> {
        self.open(SeekablePathStream::new(path)?)
    }
    pub fn openPathWithWrapper<C: Read + Seek + Send + 'static>(
        &self,
        path: impl AsRef<Path>,
        wrapper: impl FnOnce(File) -> io::Result<C>,
    ) -> io::Result<Box<dyn VCFIterator>> {
        self.open(SeekablePathStream::withWrapper(path, wrapper)?)
    }
    pub fn openResource(&self, path: &str) -> io::Result<Box<dyn VCFIterator>> {
        self.open(ParsingUtils::openResourceStream(path)?)
    }
    pub fn openResourceWithWrapper(
        &self,
        path: &str,
        wrapper: impl FnOnce(File) -> File,
    ) -> io::Result<Box<dyn VCFIterator>> {
        self.open(ParsingUtils::openResourceStreamWithWrapper(path, wrapper)?)
    }

    // IOUtil.isGZIPInputStream tests for a readable first byte and rewinds.
    // Preserve that behavior on non-seekable streams using a bounded replay
    // buffer. Limit decoder reads to the Java GZIPInputStream buffer size.
    pub(crate) fn decompressed<'a>(
        input: impl Read + 'a,
        size: usize,
    ) -> io::Result<(Input<'a>, bool)> {
        let mut input = BufReader::with_capacity(size, input);
        let mut prefix = Vec::with_capacity(size);
        let mut probe = Probe {
            input: &mut input,
            saved: &mut prefix,
            limit: size,
        };
        let gzip = MultiGzDecoder::new(&mut probe).read(&mut [0u8]).is_ok();
        if prefix.len() > size {
            return Err(io::Error::other(VCFCodecError::new(
                "java.lang.IllegalStateException",
                "isGZIPInputStream(): Could not reset stream.",
            )));
        }
        let replay = Cursor::new(prefix).chain(input);
        if gzip {
            Ok((Box::new(MultiGzDecoder::new(Chunked(replay))), true))
        } else {
            Ok((Box::new(replay), false))
        }
    }
}

struct Probe<'a, R> {
    input: &'a mut R,
    saved: &'a mut Vec<u8>,
    limit: usize,
}
impl<R: Read> Read for Probe<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let len = bytes
            .len()
            .min(512)
            .min((self.limit + 1).saturating_sub(self.saved.len()));
        let n = self.input.read(&mut bytes[..len])?;
        self.saved.extend_from_slice(&bytes[..n]);
        Ok(n)
    }
}
struct Chunked<R>(R);
impl<R: Read> Read for Chunked<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let n = bytes.len().min(512);
        self.0.read(&mut bytes[..n])
    }
}

enum Source<'a> {
    Text(Box<VCFCodec>, Lines<'a>),
    Binary(Box<BCF2Codec>, PositionalBufferedStream<Input<'a>>),
}
struct Records<'a> {
    reader: Source<'a>,
    header: Arc<VCFHeader>,
    started: bool,
    next: Option<VariantContext>,
    pending_error: Option<io::Error>,
    failed: bool,
}
impl Records<'_> {
    fn advance(&mut self) -> io::Result<Option<VariantContext>> {
        match &mut self.reader {
            Source::Text(codec, lines) => {
                if lines.hasNext()? {
                    codec.decode(&lines.nextLine()?).map_err(io::Error::other)
                } else {
                    Ok(None)
                }
            }
            Source::Binary(codec, input) => {
                if input.isDone()? {
                    Ok(None)
                } else {
                    codec.decode(input).map(Some).map_err(io::Error::other)
                }
            }
        }
    }
}
impl VCFIterator for Records<'_> {
    fn getHeader(&self) -> &VCFHeader {
        &self.header
    }
    fn peek(&self) -> Option<&VariantContext> {
        self.next.as_ref()
    }
    fn tryHasNext(&mut self) -> io::Result<bool> {
        if let Some(error) = self.pending_error.take() {
            return Err(error);
        }
        if !self.started {
            self.next = self.advance()?;
            self.started = true;
        }
        Ok(self.next.is_some())
    }
    fn nextRecord(&mut self) -> io::Result<VariantContext> {
        if !self.tryHasNext()? {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                IteratorError::NoSuchElementException,
            ));
        }
        // Compute the following record before releasing the old lookahead,
        // leaving the old value intact if decoding fails.
        let following = self.advance()?;
        Ok(std::mem::replace(&mut self.next, following).expect("checked lookahead"))
    }
}
impl Iterator for Records<'_> {
    type Item = io::Result<VariantContext>;
    fn next(&mut self) -> Option<Self::Item> {
        if !self.hasNext() {
            return None;
        }
        let value = self.nextRecord();
        self.failed = value.is_err();
        Some(value)
    }
}
impl CloseableIterator for Records<'_> {
    fn hasNext(&mut self) -> bool {
        if self.failed {
            return false;
        }
        if self.pending_error.is_some() {
            return true;
        }
        match self.tryHasNext() {
            Ok(ready) => ready,
            Err(error) => {
                self.pending_error = Some(error);
                true
            }
        }
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Remove() not supported.",
        )))
    }
    fn close(&mut self) {
        match &mut self.reader {
            Source::Text(_, lines) => lines.close(),
            Source::Binary(_, stream) => stream.close(),
        }
    }
}
