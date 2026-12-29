//! Incremental CRAI index writer and compressed CRAI text reader.
//! CRAI uses a regular streaming GZIP member, independent of CRAM block
//! compression choices.
#![allow(non_snake_case)]
use super::{
    cram::{structure::Container, CRAIEntry, CRAIIndex},
    cram_indexer::{read_container, read_headers, sam_error},
    seekablestream::SeekableStream,
    util::{CustomGzipOutputStream, GzipReader, RuntimeIOException},
    CRAMIndexer, SAMException, SAMFileHeader, SortOrder, ValidationStringency,
};
use std::io::{self, BufRead, BufWriter, ErrorKind, Read, Write};

pub struct CRAMCRAIIndexer<'a> {
    index: CRAIIndex,
    output: CustomGzipOutputStream<BufWriter<Box<dyn Write + 'a>>>,
}

fn failure(message: &str) -> io::Error {
    io::Error::new(
        ErrorKind::InvalidData,
        RuntimeIOException::withMessage(message),
    )
}

impl<'a> CRAMCRAIIndexer<'a> {
    pub fn new(output: impl Write + 'a, header: &SAMFileHeader) -> io::Result<Self> {
        if header.getSortOrder() != SortOrder::coordinate {
            return Err(sam_error(SAMException::withMessage(
                "CRAM file must be coordinate-sorted for indexing.",
            )));
        }
        let output: Box<dyn Write + 'a> = Box::new(output);
        let output = CustomGzipOutputStream::new(BufWriter::new(output), -1)
            .map_err(|_| failure("Error opening CRAI index output stream"))?;
        Ok(Self {
            index: CRAIIndex::new(),
            output,
        })
    }

    pub fn withEntries(
        output: impl Write + 'a,
        header: &SAMFileHeader,
        entries: impl AsRef<[CRAIEntry]>,
    ) -> io::Result<Self> {
        let mut indexer = Self::new(output, header)?;
        indexer.index.addEntries(entries);
        Ok(indexer)
    }

    pub fn processContainer(&mut self, container: &Container) -> io::Result<()> {
        self.index.processContainer(container)
    }

    pub fn processContainerWithStringency(
        &mut self,
        container: &Container,
        _stringency: ValidationStringency,
    ) -> io::Result<()> {
        self.processContainer(container)
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.index.writeIndex(&mut self.output)?;
        self.output
            .flush()
            .and_then(|()| self.output.close())
            .map_err(|_| failure("Error writing CRAI index to output stream"))
    }

    pub fn writeIndex(
        stream: &mut (impl SeekableStream + ?Sized),
        output: impl Write + 'a,
    ) -> io::Result<()> {
        let (version, header) = read_headers(stream)?;
        let mut index = Self::new(output, &header)?;
        loop {
            let container = read_container(stream, &version)?;
            if container.isEOF() {
                break;
            }
            index.processContainer(&container)?;
        }
        index.finish()
    }

    /// Java Scanner treats I/O failures after the GZIP header as exhaustion.
    /// The remaining text is still used, so the end of a partial entry fails.
    pub fn readIndex(input: impl Read) -> io::Result<CRAIIndex> {
        let gzip = GzipReader::from_read(input, None)
            .map_err(|_| failure("Error reading CRAI index from output stream"))?;
        // A Scanner asks for the free space of its buffer of 1024 characters. If there is none,
        // it drops the lines it has given, or doubles the buffer. The sizes of the requests
        // decide what a damaged stream still gives.
        let mut space = 1024;
        let mut reader = gzip.text(space);
        let mut result = CRAIIndex::new();
        let (mut text, mut given, mut ended) = (Vec::new(), 0, false);
        loop {
            while let Some((line, length)) = next_line(&text[given..], ended) {
                result.addEntry(
                    CRAIEntry::fromString(&String::from_utf8_lossy(line))
                        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?,
                );
                given += length;
            }
            if ended {
                return Ok(result);
            }
            if characters(&text) == space {
                if given == 0 {
                    space *= 2;
                }
                text.drain(..given);
                given = 0;
            }
            reader.set_size(space - characters(&text));
            let bytes = reader.fill_buf().unwrap_or_default();
            let count = bytes.len();
            text.extend_from_slice(bytes);
            reader.consume(count);
            ended = count == 0;
        }
    }
}

fn characters(text: &[u8]) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    String::from_utf8_lossy(text).encode_utf16().count()
}

/// The next line of `Scanner.nextLine()` and its length with the separator, if both are complete.
fn next_line(text: &[u8], ended: bool) -> Option<(&[u8], usize)> {
    for at in 0..text.len() {
        let separator = match &text[at..] {
            [b'\r'] if !ended => return None,
            [b'\r', b'\n', ..] | [0xc2, 0x85, ..] => 2,
            [b'\n' | b'\r', ..] => 1,
            [0xe2, 0x80, 0xa8 | 0xa9, ..] => 3,
            _ => continue,
        };
        return Some((&text[..at], at + separator));
    }
    (ended && !text.is_empty()).then_some((text, text.len()))
}

impl CRAMIndexer for CRAMCRAIIndexer<'_> {
    fn processContainer(
        &mut self,
        container: &Container,
        stringency: ValidationStringency,
    ) -> io::Result<()> {
        self.processContainerWithStringency(container, stringency)
    }
    fn finish(&mut self) -> io::Result<()> {
        self.finish()
    }
}
