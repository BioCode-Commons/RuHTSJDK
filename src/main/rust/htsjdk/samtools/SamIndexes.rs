//! Recognize BAI, CRAI and CSI streams, converting CRAI to a seekable BAI.
//! A caller supplying a URL provides the transport for that URL.
#![allow(non_snake_case)]
use super::{
    cram::CRAIIndex,
    seekablestream::{SeekableBufferedStream, SeekableStream},
    util::{FileExtensions, RuntimeIOException},
    SAMSequenceDictionary,
};
use flate2::read::MultiGzDecoder;
use std::{
    fmt,
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SamIndexes {
    BAI,
    CRAI,
    CSI,
}

impl SamIndexes {
    pub const fn values() -> &'static [Self] {
        &[Self::BAI, Self::CRAI, Self::CSI]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::BAI => "BAI",
            Self::CRAI => "CRAI",
            Self::CSI => "CSI",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|x| x.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.SamIndexes.{name}"))
    }
    pub const fn fileNameSuffix(self) -> &'static str {
        match self {
            Self::BAI => FileExtensions::BAI_INDEX,
            Self::CRAI => FileExtensions::CRAM_INDEX,
            Self::CSI => FileExtensions::CSI,
        }
    }
    pub const fn magic(self) -> &'static [u8] {
        match self {
            Self::BAI => b"BAI\x01",
            Self::CRAI => b"\x1f\x8b",
            Self::CSI => b"CSI\x01",
        }
    }
    fn by_suffix(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        Self::values()
            .iter()
            .copied()
            .find(|idx| name.ends_with(idx.fileNameSuffix()))
    }
    fn open<'a, R: Read + 'a>(
        name: &str,
        dictionary: &SAMSequenceDictionary,
        open: impl FnOnce() -> io::Result<R>,
    ) -> io::Result<Option<Box<dyn Read + 'a>>> {
        let Some(kind) = Self::by_suffix(name) else {
            return Ok(None);
        };
        let input = open()?;
        Ok(Some(match kind {
            Self::CRAI => Box::new(CRAIIndex::openCraiFileAsBaiStream(input, dictionary)?),
            _ => Box::new(input),
        }))
    }
    pub fn openIndexFileAsBaiOrNull(
        file: impl AsRef<Path>,
        dictionary: &SAMSequenceDictionary,
    ) -> io::Result<Option<Box<dyn Read>>> {
        let path = file.as_ref();
        Self::open(&path.to_string_lossy(), dictionary, || File::open(path))
    }
    /// Match the suffix of the URL's file component before opening it.
    /// Java URL.getFile includes the query string and excludes the fragment.
    pub fn openIndexUrlAsBaiOrNull<'a, R: Read + 'a>(
        url: &str,
        dictionary: &SAMSequenceDictionary,
        open: impl FnOnce(&str) -> io::Result<R>,
    ) -> io::Result<Option<Box<dyn Read + 'a>>> {
        let parts = url.split_once('#').map_or(url, |(p, _)| p);
        let file = parts.split_once("://").map_or(parts, |(_, body)| {
            body.find('/').map_or("", |pos| &body[pos..])
        });
        Self::open(file, dictionary, || open(url))
    }

    /// Keep the prefix on a non-seekable stream, including when the
    /// underlying reader returns only one byte at a time.
    pub fn asBaiStreamOrNull<'a>(
        input: impl Read + 'a,
        dictionary: &SAMSequenceDictionary,
    ) -> io::Result<Option<Box<dyn Read + 'a>>> {
        let mut input = BufReader::new(input);
        let mut prefix = Vec::with_capacity(4);
        loop {
            let mut byte = [0];
            match input.read_exact(&mut byte) {
                Ok(()) => prefix.push(byte[0]),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(e),
            }
            let Some(idx) = Self::values()
                .iter()
                .find(|x| x.magic().starts_with(&prefix))
            else {
                return Ok(None);
            };
            if prefix.len() == idx.magic().len() {
                let stream = io::Cursor::new(prefix).chain(input);
                return Ok(Some(match idx {
                    Self::CRAI => Box::new(CRAIIndex::openCraiFileAsBaiStream(stream, dictionary)?),
                    _ => Box::new(stream),
                }));
            }
        }
    }

    pub fn asBaiSeekableStreamOrNull<'a>(
        input: impl SeekableStream + 'a,
        dictionary: &SAMSequenceDictionary,
    ) -> io::Result<Option<Box<dyn SeekableStream + 'a>>> {
        let mut buffered = SeekableBufferedStream::new(input);
        for &idx in Self::values() {
            buffered.seek(0)?;
            if idx.starts_with_magic(&mut buffered)? {
                buffered.seek(0)?;
                return Ok(Some(match idx {
                    Self::CRAI => {
                        let index = super::CRAMCRAIIndexer::read_seekable_index(buffered)?;
                        Box::new(CRAIIndex::as_bai_stream(index, dictionary)?)
                    }
                    _ => Box::new(buffered),
                }));
            }
        }
        Ok(None)
    }
    fn starts_with_magic(self, reader: &mut impl Read) -> io::Result<bool> {
        for &expected in self.magic() {
            let mut byte = [0];
            match reader.read_exact(&mut byte) {
                Ok(()) if byte[0] == expected => (),
                Ok(()) => return Ok(false),
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }
    /// Detection unwraps a GZIP stream before testing for CSI. The BAI
    /// conversion methods above instead recognize raw CSI and treat any
    /// GZIP signature as CRAI, as in the corresponding Java overloads.
    pub fn getSAMIndexTypeFromStream(
        stream: &mut (impl SeekableStream + ?Sized),
    ) -> Result<Option<Self>, RuntimeIOException> {
        Self::detect(stream).map_err(|e| {
            RuntimeIOException::withMessageAndCause("Error interrogating index input stream", e)
        })
    }
    fn detect(stream: &mut (impl SeekableStream + ?Sized)) -> io::Result<Option<Self>> {
        stream.seek(0)?;
        let mut buffered = SeekableBufferedStream::new(&mut *stream);
        let gzip = Read::read(&mut MultiGzDecoder::new(&mut buffered), &mut [0u8]).is_ok();
        buffered.seek(0)?;
        let kind = if gzip {
            let mut decoded = MultiGzDecoder::new(buffered);
            Some(if Self::CSI.starts_with_magic(&mut decoded)? {
                Self::CSI
            } else {
                Self::CRAI
            })
        } else if Self::BAI.starts_with_magic(&mut buffered)? {
            Some(Self::BAI)
        } else {
            None
        };
        stream.seek(0)?;
        Ok(kind)
    }
}
impl fmt::Display for SamIndexes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
