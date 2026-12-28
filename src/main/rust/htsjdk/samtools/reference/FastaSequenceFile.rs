/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Streaming FASTA reader, including gzip and concatenated BGZF members.
#![allow(non_snake_case)]

use super::super::{
    seekablestream::SeekableStream, util::FastLineReader, Defaults, SAMException,
    SAMSequenceDictionary, SAMSequenceRecord,
};
use super::{AbstractFastaSequenceFile as Metadata, ReferenceSequence, ReferenceSequenceFile};
use crate::htsjdk::{
    beta::io::bundle::{BundleResource, BundleResourceError, BundleResourceType, IOPathResource},
    io::IOPath,
};
use flate2::read::MultiGzDecoder;
use std::{
    cell::RefCell,
    fs::File,
    io::{self, Read},
    path::Path,
    rc::Rc,
    sync::Arc,
};

type Shared<'a> = Rc<RefCell<dyn SeekableStream + 'a>>;
struct AsRead<'a>(Shared<'a>);
impl Read for AsRead<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        Ok(self.0.borrow_mut().readBuffer(output)?.max(0) as usize)
    }
}
type Lines<'a> = FastLineReader<Box<dyn Read + 'a>>;
pub struct FastaSequenceFile<'a> {
    metadata: Metadata,
    truncate: bool,
    stream: Option<Shared<'a>>,
    provider: Option<Arc<dyn BundleResource>>,
    lines: Lines<'a>,
    ordinal: i32,
    closed: bool,
}

fn open(path: &Path) -> Result<Lines<'static>, SAMException> {
    let input = File::open(path).map_err(|err| {
        SAMException::withMessageAndCause(format!("Error opening file: {}", path.display()), err)
    })?;
    let reader: Box<dyn Read> = if path.to_string_lossy().ends_with(".gz") {
        Box::new(MultiGzDecoder::new(input))
    } else {
        Box::new(input)
    };
    FastLineReader::new(reader).map_err(SAMException::withCause)
}

impl FastaSequenceFile<'static> {
    /// Open a path and fetch the first sequence in HTSJDK traversal order.
    /// The default dictionary is looked up only after a valid first name.
    /// An empty file, an open failure or a malformed name never consults it.
    pub fn openWithFirstSequence(
        path: impl AsRef<Path>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<(Self, Option<ReferenceSequence>), SAMException> {
        use super::super::util::IOUtil;
        let path = path.as_ref();
        let metadata = Metadata::fromPaths(path, None)?;
        let reader = IOUtil::openFileForReading(path)
            .map_err(|e| SAMException::withMessageAndCause(e.to_string(), e))?;
        let mut file = Self {
            metadata,
            truncate: truncateNamesAtWhitespace,
            stream: None,
            provider: None,
            lines: FastLineReader::new(reader).map_err(SAMException::withCause)?,
            ordinal: -1,
            closed: false,
        };
        let first = file.next_sequence(Some(path))?;
        Ok((file, first))
    }

    /// Open a sequential reader with an explicitly supplied dictionary, if
    /// any. Like the IOPath overload, preserve the original identifier in
    /// diagnostics even when it is a relative path or a file URI.
    pub fn fromIOPath(
        path: impl IOPath + Send + Sync + 'static,
        dictionary: Option<&dyn IOPath>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<Self, BundleResourceError> {
        Self::fromSharedIOPath(Arc::new(path), dictionary, truncateNamesAtWhitespace)
    }

    /// Retain the path's configured provider so reset can reopen the source.
    pub fn fromSharedIOPath(
        path: Arc<dyn IOPath + Send + Sync>,
        dictionary: Option<&dyn IOPath>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<Self, BundleResourceError> {
        let source = path.getRawInputString().to_owned();
        let resource =
            IOPathResource::fromShared(path, BundleResourceType::CT_HAPLOID_REFERENCE, None)?;
        let dictionary = super::ReferenceSequenceFileFactory::path_dictionary(dictionary)?;
        Self::from_provider(
            &source,
            Arc::new(resource),
            dictionary,
            truncateNamesAtWhitespace,
        )
        .map_err(|e| BundleResourceError::new(e.getClassName(), e.to_string()))
    }

    // Path-backed providers reopen the stream on reset, including for gzip
    // input. The separate seekable-stream API retains the caller's cursor.
    pub(super) fn from_provider(
        source: &str,
        provider: Arc<dyn BundleResource>,
        dictionary: Option<SAMSequenceDictionary>,
        truncate: bool,
    ) -> Result<Self, SAMException> {
        let lines = Self::provider_lines(provider.as_ref())?;
        Ok(Self {
            metadata: Metadata::fromSource(source, dictionary),
            truncate,
            stream: None,
            provider: Some(provider),
            lines,
            ordinal: -1,
            closed: false,
        })
    }

    fn provider_lines(resource: &dyn BundleResource) -> Result<Lines<'static>, SAMException> {
        let failure = || {
            SAMException::withMessage(format!("Cannot open file: {}", resource.getDisplayName()))
        };
        let input = resource
            .getInputStream()
            .map_err(|_| failure())?
            .ok_or_else(failure)?;
        let gzip = resource
            .getIOPath()
            .and_then(|p| p.getURIPath())
            .is_some_and(|p| p.ends_with(".gz"));
        let reader: Box<dyn Read> = if gzip {
            Box::new(MultiGzDecoder::new(input))
        } else {
            input
        };
        FastLineReader::new(reader).map_err(SAMException::withCause)
    }

    pub fn new(
        path: impl AsRef<Path>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Ok(Self {
            metadata: Metadata::new(path)?,
            lines: open(path)?,
            truncate: truncateNamesAtWhitespace,
            stream: None,
            provider: None,
            ordinal: -1,
            closed: false,
        })
    }
    pub fn fromPaths(
        path: impl AsRef<Path>,
        dictionary: Option<&Path>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<Self, SAMException> {
        let path = path.as_ref();
        Ok(Self {
            metadata: Metadata::fromPaths(path, dictionary)?,
            lines: open(path)?,
            truncate: truncateNamesAtWhitespace,
            stream: None,
            provider: None,
            ordinal: -1,
            closed: false,
        })
    }
}

impl<'a> FastaSequenceFile<'a> {
    pub fn fromStream(
        source: impl Into<String>,
        stream: impl SeekableStream + 'a,
        dictionary: Option<SAMSequenceDictionary>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<Self, SAMException> {
        let stream: Shared<'a> = Rc::new(RefCell::new(stream));
        let lines = Self::stream_lines(&stream)?;
        Ok(Self {
            metadata: Metadata::fromSource(source, dictionary),
            truncate: truncateNamesAtWhitespace,
            stream: Some(stream),
            provider: None,
            lines,
            ordinal: -1,
            closed: false,
        })
    }
    fn stream_lines(stream: &Shared<'a>) -> Result<Lines<'a>, SAMException> {
        let input: Box<dyn Read + 'a> = Box::new(AsRead(Rc::clone(stream)));
        FastLineReader::new(input).map_err(SAMException::withCause)
    }
    fn read_name(&mut self) -> Result<Option<String>, SAMException> {
        self.lines.skipNewlines().map_err(SAMException::withCause)?;
        if self.lines.eof() {
            return Ok(None);
        }
        let marker = self.lines.getByte().map_err(SAMException::withCause)?;
        let source = self.metadata.getSource();
        if marker != b'>' {
            return Err(SAMException::withMessage(format!("Format exception reading FASTA {source}.  Expected > but saw chr({}) at start of sequence with index {}",marker as i8,self.ordinal)));
        }
        let mut data = [0u8; 4096];
        let n = self
            .lines
            .readToEndOfOutputBufferOrEoln(&mut data, 0)
            .map_err(SAMException::withCause)?;
        if n == data.len() && !self.lines.atEoln().map_err(SAMException::withCause)? {
            return Err(SAMException::withMessage(format!(
                "Sequence name too long in FASTA {source}"
            )));
        }
        if n == 0 {
            return Err(SAMException::withMessage(format!(
                "Missing sequence name in FASTA {source}"
            )));
        }
        let name: String = data[..n].iter().copied().map(char::from).collect();
        let name = name.trim_matches(|c| c <= ' ');
        Ok(Some(
            if self.truncate {
                SAMSequenceRecord::truncateSequenceName(name)
            } else {
                name
            }
            .to_owned(),
        ))
    }
    fn read_bases(&mut self, known: Option<usize>) -> io::Result<Vec<u8>> {
        let initial = Defaults::NON_ZERO_BUFFER_SIZE as usize;
        let mut data = vec![0u8; known.map_or(initial, |n| n.min(initial))];
        let mut len = 0;
        while !self.lines.eof() {
            let line_start = self.lines.skipNewlines()?;
            if self.lines.eof() || (line_start && self.lines.peekByte()? == b'>') {
                break;
            }
            len += self.lines.readToEndOfOutputBufferOrEoln(&mut data, len)?;
            while len > 0 && matches!(data[len-1],9..=13|28..=32) {
                len -= 1;
            }
            if known == Some(len) {
                let mut discard = [0; 1024];
                while !self.lines.eof() && !self.lines.atEoln()? {
                    self.lines.readToEndOfOutputBufferOrEoln(&mut discard, 0)?;
                }
                break;
            }
            if len == data.len() {
                let next = len
                    .saturating_mul(2)
                    .min(known.unwrap_or(i32::MAX as usize));
                if next <= len {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "FASTA sequence too long",
                    ));
                }
                data.resize(next, 0);
            }
        }
        data.truncate(len);
        data.shrink_to_fit();
        Ok(data)
    }
    fn next_sequence(
        &mut self,
        lookup: Option<&Path>,
    ) -> Result<Option<ReferenceSequence>, SAMException> {
        self.ordinal = self.ordinal.wrapping_add(1);
        if self.closed {
            return Ok(None);
        }
        let Some(name) = self.read_name()? else {
            self.close().map_err(SAMException::withCause)?;
            return Ok(None);
        };
        if let Some(path) = lookup {
            self.metadata.findAndLoadSequenceDictionary(path)?;
        }
        let known = if let Some(dict) = self.getSequenceDictionary() {
            let sequence = dict.getSequenceByIndex(self.ordinal).ok_or_else(|| {
                SAMException::withMessage(
                    "Sequence dictionary contains fewer sequences than the FASTA file",
                )
            })?;
            usize::try_from(sequence.getSequenceLength()).ok()
        } else {
            None
        };
        let bases = self.read_bases(known).map_err(SAMException::withCause)?;
        Ok(Some(ReferenceSequence::new(name, self.ordinal, bases)))
    }
}

impl ReferenceSequenceFile for FastaSequenceFile<'_> {
    fn getSequenceDictionary(&self) -> Option<&SAMSequenceDictionary> {
        self.metadata.getSequenceDictionary()
    }
    fn nextSequence(&mut self) -> Result<Option<ReferenceSequence>, SAMException> {
        self.next_sequence(None)
    }
    fn reset(&mut self) -> Result<(), SAMException> {
        self.ordinal = -1;
        if let Some(stream) = &self.stream {
            stream.borrow_mut().seek(0).map_err(|e| {
                SAMException::withMessageAndCause(
                    "Problem seeking to start of stream during reset",
                    e,
                )
            })?;
            self.lines = Self::stream_lines(stream)?;
        } else if let Some(provider) = &self.provider {
            self.lines.close();
            self.lines = FastaSequenceFile::provider_lines(provider.as_ref())?;
        } else if let Some(path) = self.metadata.getPath() {
            self.lines.close();
            self.lines = open(path)?;
        }
        self.closed = false;
        Ok(())
    }
    fn isIndexed(&self) -> bool {
        false
    }
    fn getSequence(&mut self, _contig: &str) -> Result<Option<ReferenceSequence>, SAMException> {
        Err(self.metadata.unindexed())
    }
    fn getSubsequenceAt(
        &mut self,
        _contig: &str,
        _start: i64,
        _stop: i64,
    ) -> Result<Option<ReferenceSequence>, SAMException> {
        Err(self.metadata.unindexed())
    }
    fn toString(&self) -> String {
        self.metadata.toString()
    }
    fn close(&mut self) -> io::Result<()> {
        if !self.closed {
            self.closed = true;
            self.lines.close();
            if let Some(stream) = &self.stream {
                stream.borrow_mut().close()?;
            }
        }
        Ok(())
    }
}
