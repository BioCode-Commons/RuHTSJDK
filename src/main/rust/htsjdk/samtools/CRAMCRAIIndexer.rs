//! Incremental CRAI index writer and compressed CRAI text reader.
//! CRAI uses a regular streaming GZIP member, independent of CRAM block
//! compression choices.
#![allow(non_snake_case)]
use super::{
    cram::{structure::Container, CRAIEntry, CRAIIndex},
    cram_indexer::{read_container, read_headers, sam_error},
    seekablestream::SeekableStream,
    util::{CustomGzipOutputStream, RuntimeIOException},
    CRAMIndexer, SAMException, SAMFileHeader, SortOrder, ValidationStringency,
};
use flate2::read::MultiGzDecoder;
use std::io::{self, BufRead, BufReader, BufWriter, ErrorKind, Read, Write};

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
    /// Emit any remaining text before returning the partial index. A malformed
    /// entry still fails even if the GZIP trailer is also invalid.
    pub fn readIndex(input: impl Read) -> io::Result<CRAIIndex> {
        Self::read_entries(Self::scanner(input)?)
    }

    pub(super) fn read_seekable_index(
        mut input: impl Read + SeekableStream,
    ) -> io::Result<CRAIIndex> {
        // CRAMCRAIIndexer closes its Scanner in finally. A stream whose
        // GZIP header failed to open never had a scanner to close.
        let reader = Self::scanner(&mut input)?;
        let result = Self::read_entries(reader);
        let _ = input.close();
        result
    }

    fn scanner(input: impl Read) -> io::Result<impl BufRead> {
        let decoded = MultiGzDecoder::new(input);
        if decoded.header().is_none() {
            return Err(failure("Error reading CRAI index from output stream"));
        }
        Ok(BufReader::new(decoded))
    }

    fn read_entries(mut reader: impl BufRead) -> io::Result<CRAIIndex> {
        let mut result = CRAIIndex::new();
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let count = reader.read_until(b'\n', &mut bytes);
            if bytes.is_empty() {
                break;
            }
            let text = String::from_utf8_lossy(&bytes);
            // Scanner recognizes CRLF as one separator and accepts lone CR,
            // next-line, line-separator and paragraph-separator characters.
            let text = text
                .strip_suffix("\r\n")
                .map(|s| format!("{s}\n"))
                .map_or(text, std::borrow::Cow::Owned);
            for line in text.split_terminator(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) {
                result.addEntry(
                    CRAIEntry::fromString(line)
                        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?,
                );
            }
            if count.is_err() {
                break;
            }
        }
        Ok(result)
    }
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
