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
    seekablestream::SeekableStream,
    util::{heap_limit, FastLineReader, GzipReader},
    Defaults, SAMException, SAMSequenceDictionary, SAMSequenceRecord,
};
use super::{AbstractFastaSequenceFile as Metadata, ReferenceSequence, ReferenceSequenceFile};
use crate::htsjdk::samtools::util::java_trim;
use crate::htsjdk::{
    beta::io::bundle::{BundleResource, BundleResourceError, BundleResourceType, IOPathResource},
    io::IOPath,
};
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

// Opening a gzip member parses its header. A short deflate payload or
// trailer is reported later by FastLineReader, even on its initial refill.
fn read_error(message: impl Into<String>, error: io::Error) -> SAMException {
    let error = match error.downcast::<SAMException>() {
        Ok(exception) => return exception,
        Err(error) => error,
    };
    SAMException::withMessageAndCause(message, error)
}

fn input_error(error: io::Error) -> SAMException {
    read_error("Exception reading InputStream", error)
}

fn open(path: &Path) -> Result<Lines<'static>, SAMException> {
    let opening = |err| read_error(format!("Error opening file: {}", path.display()), err);
    let input = File::open(path).map_err(|error| {
        let class = match error.kind() {
            io::ErrorKind::NotFound => "java.nio.file.NoSuchFileException",
            io::ErrorKind::PermissionDenied => "java.nio.file.AccessDeniedException",
            _ => return opening(error),
        };
        SAMException::withMessageAndCause(
            format!("Error opening file: {}", path.display()),
            SAMException::withClassName(class, path.display().to_string()),
        )
    })?;
    let reader: Box<dyn Read> = if path.to_string_lossy().ends_with(".gz") {
        let input = GzipReader::from_read(input, Some(path)).map_err(opening)?;
        Box::new(input.joined(FastLineReader::<File>::BUFFER))
    } else {
        Box::new(input)
    };
    FastLineReader::new(reader).map_err(input_error)
}

impl FastaSequenceFile<'static> {
    /// Open a path and fetch the first sequence in HTSJDK traversal order.
    /// The default dictionary is looked up only after a valid first name.
    /// An empty file, an open failure or a malformed name never consults it.
    pub fn openWithFirstSequence(
        path: impl AsRef<Path>,
        truncateNamesAtWhitespace: bool,
    ) -> Result<(Self, Option<ReferenceSequence>), SAMException> {
        let mut file = Self::new(path, truncateNamesAtWhitespace)?;
        let first = file.nextSequence()?;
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
        let path = resource.getIOPath().and_then(|p| p.getURIPath());
        let gzip = path.is_some_and(|p| p.ends_with(".gz"));
        let reader: Box<dyn Read> = if gzip {
            let input = GzipReader::from_read(input, path.map(Path::new)).map_err(input_error)?;
            Box::new(input.joined(FastLineReader::<File>::BUFFER))
        } else {
            input
        };
        FastLineReader::new(reader).map_err(input_error)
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
        FastLineReader::new(input).map_err(input_error)
    }
    fn read_name(&mut self) -> Result<Option<String>, SAMException> {
        self.lines.skipNewlines().map_err(input_error)?;
        if self.lines.eof() {
            return Ok(None);
        }
        let marker = self.lines.getByte().map_err(input_error)?;
        let source = self.metadata.getSource();
        if marker != b'>' {
            return Err(SAMException::withMessage(format!("Format exception reading FASTA {source}.  Expected > but saw chr({}) at start of sequence with index {}",marker as i8,self.ordinal)));
        }
        let mut data = [0u8; 4096];
        let n = self
            .lines
            .readToEndOfOutputBufferOrEoln(&mut data, 0)
            .map_err(input_error)?;
        if n == data.len() && !self.lines.atEoln().map_err(input_error)? {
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
        let name = java_trim(&name);
        Ok(Some(
            if self.truncate {
                SAMSequenceRecord::truncateSequenceName(name)
            } else {
                name
            }
            .to_owned(),
        ))
    }
    // Equivalence: EQH-FASTA-SEQUENTIAL
    /// Java reads into an array and trims white space at the end of each piece. The array has
    /// the length given by the dictionary. Without one it starts small and doubles when it is
    /// full. `limit` is the size of that array: it decides where a long line is cut into
    /// pieces.
    fn read_bases(&mut self, known: Option<usize>) -> io::Result<Vec<u8>> {
        let mut limit = known.unwrap_or(Defaults::NON_ZERO_BUFFER_SIZE as usize);
        let mut data = Vec::new();
        // The length in a dictionary may be wrong. Without this memory the buffer grows.
        if let Some(length) = known {
            heap_limit::check(length)?;
            let _ = data.try_reserve_exact(length);
        }
        while !self.lines.eof() {
            let line_start = self.lines.skipNewlines()?;
            if self.lines.eof() || (line_start && self.lines.peekByte()? == b'>') {
                break;
            }
            self.lines.appendToEoln(&mut data, limit)?;
            while matches!(data.last(), Some(9..=13 | 28..=32)) {
                data.pop();
            }
            if known == Some(data.len()) {
                let mut discard = [0; 1024];
                while !self.lines.eof() && !self.lines.atEoln()? {
                    let n = self.lines.readToEndOfOutputBufferOrEoln(&mut discard, 0)?;
                    if discard[..n].iter().any(|&b| !matches!(b, 9..=13 | 28..=32)) {
                        self.metadata.warn_incomplete(
                            "has a sequence that is longer than its dictionary states",
                        );
                    }
                }
                break;
            }
            if data.len() == limit {
                limit *= 2;
                // Java's int wraps around at 2^30 bases.
                if limit > i32::MAX as usize {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        SAMException::withClassName(
                            "java.lang.NegativeArraySizeException",
                            (limit as i32).to_string(),
                        ),
                    ));
                }
                heap_limit::check(limit)?;
            }
        }
        if known.is_some_and(|length| data.len() < length) {
            self.metadata
                .warn_incomplete("has a sequence that is shorter than its dictionary states");
        }
        data.shrink_to_fit();
        Ok(data)
    }
}

impl ReferenceSequenceFile for FastaSequenceFile<'_> {
    fn getSequenceDictionary(&self) -> Result<Option<&SAMSequenceDictionary>, SAMException> {
        self.metadata.getSequenceDictionary()
    }
    fn nextSequence(&mut self) -> Result<Option<ReferenceSequence>, SAMException> {
        self.ordinal = self.ordinal.wrapping_add(1);
        if self.closed {
            return Ok(None);
        }
        let Some(name) = self.read_name()? else {
            self.close().map_err(SAMException::withCause)?;
            return Ok(None);
        };
        let known = if let Some(dict) = self.getSequenceDictionary()? {
            let sequence = dict.getSequenceByIndex(self.ordinal).ok_or_else(|| {
                SAMException::nullPointer(
                    r#"Cannot invoke "htsjdk.samtools.SAMSequenceRecord.getSequenceLength()" because the return value of "htsjdk.samtools.SAMSequenceDictionary.getSequence(int)" is null"#,
                )
            })?;
            match sequence.getSequenceLength() {
                -1 => None,
                length => Some(usize::try_from(length).map_err(|_| {
                    // Java creates an array of this length.
                    let class = "java.lang.NegativeArraySizeException";
                    SAMException::withClassName(class, length.to_string())
                })?),
            }
        } else {
            None
        };
        let bases = self.read_bases(known).map_err(input_error)?;
        Ok(Some(ReferenceSequence::new(name, self.ordinal, bases)))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn short_sequence_is_returned_with_a_warning() {
        use crate::htsjdk::samtools::util::input_warnings;
        let path = std::env::temp_dir().join(format!("short-sequence-{}.fa", std::process::id()));
        let dictionary = path.with_extension("dict");
        fs::write(&path, ">one\nACT\n").unwrap();
        fs::write(&dictionary, "@SQ\tSN:one\tLN:4\n").unwrap();
        let (_, first) = FastaSequenceFile::openWithFirstSequence(&path, true).unwrap();
        assert_eq!(first.unwrap().getBases(), b"ACT");
        assert!(input_warnings::has_warned(path.to_str().unwrap()));
        fs::remove_file(path).unwrap();
        fs::remove_file(dictionary).unwrap();
    }

    #[test]
    fn first_name_precedes_lookup_and_the_returned_reader_continues() {
        let path = std::env::temp_dir().join(format!("first-name-{}.fa", std::process::id()));
        let dictionary = path.with_extension("dict");
        fs::write(&dictionary, "@SQ\tSN:one\tLN:bad\n").unwrap();
        let open = || FastaSequenceFile::openWithFirstSequence(&path, true);
        fs::write(&path, "\n").unwrap();
        assert!(open().unwrap().1.is_none());
        fs::write(&path, ">\n").unwrap();
        let Err(error) = open() else {
            panic!("expected a missing name")
        };
        assert!(error
            .getMessage()
            .unwrap()
            .contains("Missing sequence name"));
        fs::write(&path, ">one words\nACT\n>two\nG\n").unwrap();
        assert!(open().is_err());
        fs::write(&dictionary, "@SQ\tSN:one\tLN:3\n@SQ\tSN:two\tLN:1\n").unwrap();
        let (mut file, first) = open().unwrap();
        let first = first.unwrap();
        assert_eq!(first.getName(), "one");
        assert_eq!(first.getBases(), b"ACT");
        assert_eq!(file.getSequenceDictionary().unwrap().unwrap().size(), 2);
        let second = file.nextSequence().unwrap().unwrap();
        assert_eq!(second.getName(), "two");
        assert_eq!(second.getContigIndex(), 1);
        assert!(file.nextSequence().unwrap().is_none());
        fs::remove_file(path).unwrap();
        fs::remove_file(dictionary).unwrap();
    }
}
