/*
 * The MIT License
 *
 * Copyright (c) 2018 The Broad Institute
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

//! Streaming FASTA output with optional index and sequence dictionary.
//! The FAI columns count uncompressed bytes, including the UTF-8 header.
//! Explicit close finishes the last record and all configured sidecars.
#![allow(non_snake_case)]

use super::super::{
    util::{BlockCompressedOutputStream, SequenceUtil},
    SAMException, SAMSequenceDictionaryCodec, SAMSequenceRecord,
};
use super::{FastaReferenceWriterBuilder as Builder, ReferenceSequence};
use md5::{Digest, Md5};
use std::{
    collections::HashSet,
    fmt,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

// Only Files.newOutputStream failures carry an NIO path. Errors from a
// caller-supplied stream and later write/close failures remain IOExceptions.
#[derive(Debug)]
struct OpenFailure {
    path: PathBuf,
    cause: io::Error,
}
impl OpenFailure {
    fn class_name(&self) -> &'static str {
        match self.cause.kind() {
            io::ErrorKind::NotFound => "java.nio.file.NoSuchFileException",
            io::ErrorKind::PermissionDenied => "java.nio.file.AccessDeniedException",
            io::ErrorKind::AlreadyExists => "java.nio.file.FileAlreadyExistsException",
            _ => "java.nio.file.FileSystemException",
        }
    }
}
impl fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.display().fmt(f)?;
        if self.class_name() == "java.nio.file.FileSystemException" {
            let text = self.cause.to_string();
            let reason = text
                .split_once(" (os error ")
                .map_or(text.as_str(), |(s, _)| s);
            write!(f, ": {reason}")?;
        }
        Ok(())
    }
}
impl std::error::Error for OpenFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.cause)
    }
}

#[derive(Debug)]
pub enum FastaReferenceWriterError {
    IllegalArgument(String),
    IllegalState(String),
    ArrayIndex(String),
    Sam(SAMException),
    Io(io::Error),
}
use FastaReferenceWriterError as Failure;
type Result<T> = std::result::Result<T, Failure>;
impl Failure {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::ArrayIndex(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::Sam(e) => e.getClassName(),
            Self::Io(e) => e
                .get_ref()
                .and_then(|source| source.downcast_ref::<OpenFailure>())
                .map_or("java.io.IOException", OpenFailure::class_name),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::IllegalArgument(s) | Self::IllegalState(s) | Self::ArrayIndex(s) => {
                Some(s.clone())
            }
            Self::Sam(e) => e.getMessage().map(str::to_owned),
            Self::Io(e) => Some(e.to_string()),
        }
    }
    pub(super) fn argument(message: impl Into<String>) -> Self {
        Self::IllegalArgument(message.into())
    }
    pub(super) fn open(path: &Path, cause: io::Error) -> Self {
        let error = OpenFailure {
            path: path.to_owned(),
            cause,
        };
        Self::Io(io::Error::new(error.cause.kind(), error))
    }
    fn state(message: impl Into<String>) -> Self {
        Self::IllegalState(message.into())
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().as_deref().unwrap_or(self.className()))
    }
}
impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Sam(e) => Some(e),
            _ => None,
        }
    }
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<SAMException> for Failure {
    fn from(e: SAMException) -> Self {
        Self::Sam(e)
    }
}

pub(super) type Output<'a> = Box<dyn Write + 'a>;
pub(super) enum Destination<'a> {
    Plain(Output<'a>),
    Bgzf(Box<BlockCompressedOutputStream<'a>>, bool),
}
impl Destination<'_> {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Plain(out) => out.write_all(bytes),
            Self::Bgzf(out, _) => out.write_all(bytes),
        }
    }
    fn finish(&mut self) -> Result<()> {
        match self {
            Self::Plain(out) => out.flush()?,
            Self::Bgzf(out, indexed) => {
                out.close()?;
                // Upstream installs a GZI indexer even when both outputs
                // were disabled. The missing output is reported at close.
                if !*indexed {
                    return Err(Failure::argument("null output path"));
                }
            }
        }
        Ok(())
    }
}
pub struct FastaReferenceWriter<'a> {
    fasta: Option<Destination<'a>>,
    index: Option<BufWriter<Output<'a>>>,
    dictionary: Option<SAMSequenceDictionaryCodec<BufWriter<Output<'a>>>>,
    digest: Option<Md5>,
    names: HashSet<String>,
    default_width: i32,
    width: i32,
    line: i32,
    count: i64,
    position: i64,
    offset: i64,
    name: Option<String>,
}
impl<'a> FastaReferenceWriter<'a> {
    pub const DEFAULT_BASES_PER_LINE: i32 = 60;
    pub const HEADER_START_CHAR: char = '>';
    pub const HEADER_NAME_AND_DESCRIPTION_SEPARATOR: char = ' ';
    pub(super) fn new(
        width: i32,
        md5: bool,
        fasta: Destination<'a>,
        index: Option<Output<'a>>,
        dict: Option<Output<'a>>,
    ) -> Result<Self> {
        let mut dictionary = SAMSequenceDictionaryCodec::new(BufWriter::new(
            dict.unwrap_or_else(|| Box::new(io::sink())),
        ));
        dictionary.encodeHeaderLine(false)?;
        Ok(Self {
            fasta: Some(fasta),
            index: Some(BufWriter::new(
                index.unwrap_or_else(|| Box::new(io::sink())),
            )),
            dictionary: Some(dictionary),
            digest: md5.then(Md5::new),
            names: HashSet::new(),
            default_width: width,
            width,
            line: 0,
            count: 0,
            position: 0,
            offset: 0,
            name: None,
        })
    }
    fn ensure_open(&self) -> Result<()> {
        if self.fasta.is_none() {
            return Err(Failure::state("already closed"));
        }
        Ok(())
    }
    fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.fasta
            .as_mut()
            .ok_or_else(|| Failure::state("already closed"))?
            .send(bytes)?;
        self.position = self.position.wrapping_add(bytes.len() as i64);
        Ok(())
    }
    fn validate_name(name: &str) -> Result<()> {
        if name.is_empty() {
            return Err(Failure::argument("The string is empty: Sequence name"));
        }
        for c in name.chars() {
            if matches!(c, '\u{1c}'..='\u{1f}')
                || (c.is_whitespace()
                    && !matches!(c, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}'))
            {
                return Err(Failure::argument(format!(
                    "the input name contains blank characters: '{name}'"
                )));
            }
            if c.is_control() {
                return Err(Failure::argument(format!(
                    "the input name contains control characters: '{name}'"
                )));
            }
        }
        Ok(())
    }
    pub fn startSequence<'s>(
        &mut self,
        sequenceName: impl Into<Option<&'s str>>,
    ) -> Result<&mut Self> {
        self.startSequenceWithOptions(sequenceName, None, self.default_width)
    }
    pub fn startSequenceWithWidth<'s>(
        &mut self,
        sequenceName: impl Into<Option<&'s str>>,
        basesPerLine: i32,
    ) -> Result<&mut Self> {
        Builder::checkBasesPerLine(basesPerLine)?;
        self.startSequenceWithOptions(sequenceName, None, basesPerLine)
    }
    pub fn startSequenceWithDescription<'s, 'd>(
        &mut self,
        sequenceName: impl Into<Option<&'s str>>,
        description: impl Into<Option<&'d str>>,
    ) -> Result<&mut Self> {
        self.startSequenceWithOptions(sequenceName, description, self.default_width)
    }
    pub fn startSequenceWithOptions<'s, 'd>(
        &mut self,
        sequenceName: impl Into<Option<&'s str>>,
        description: impl Into<Option<&'d str>>,
        basesPerLine: i32,
    ) -> Result<&mut Self> {
        self.ensure_open()?;
        let name = sequenceName
            .into()
            .ok_or_else(|| Failure::argument("Sequence name cannot be null."))?;
        Self::validate_name(name)?;
        let description = description.into().unwrap_or_default();
        if description.chars().any(|c| c.is_control() && c != '\t') {
            return Err(Failure::argument(format!(
                "the input name contains non-tab control characters: '{description}'"
            )));
        }
        Builder::checkBasesPerLine(basesPerLine)?;
        self.close_sequence()?;
        if self.names.contains(name) {
            return Err(Failure::state(format!(
                "the input sequence name '{name}' has already been added"
            )));
        }
        self.name = Some(name.to_owned());
        self.width = basesPerLine;
        let separator = if description.is_empty() { "" } else { " " };
        self.send(format!(">{name}{separator}{description}").as_bytes())?;
        self.send(b"\n")?;
        self.offset = self.position;
        if let Some(digest) = self.digest.as_mut() {
            *digest = Md5::new();
        }
        Ok(self)
    }
    fn close_sequence(&mut self) -> Result<()> {
        let Some(name) = self.name.as_deref() else {
            return Ok(());
        };
        if self.count == 0 {
            return Err(Failure::state("no base was added"));
        }
        self.names.insert(name.to_owned());
        let index = self
            .index
            .as_mut()
            .ok_or_else(|| Failure::state("already closed"))?;
        writeln!(
            index,
            "{name}\t{}\t{}\t{}\t{}",
            self.count,
            self.offset,
            self.width,
            self.width.wrapping_add(1)
        )?;
        let mut sequence = SAMSequenceRecord::new(name, self.count as i32)?;
        if let Some(digest) = self.digest.as_mut() {
            let hash = std::mem::take(digest).finalize();
            sequence.setMd5(Some(&format!("{hash:x}")));
        }
        self.dictionary
            .as_mut()
            .ok_or_else(|| Failure::state("already closed"))?
            .encodeSequenceRecord(&sequence)?;
        self.send(b"\n")?;
        self.count = 0;
        self.line = 0;
        self.name = None;
        Ok(())
    }
    pub fn appendBasesString(&mut self, bases: &str) -> Result<&mut Self> {
        if bases.is_ascii() {
            return self.appendBases(bases.as_bytes());
        }
        let ascii: Vec<_> = bases
            .chars()
            .map(|c| if c.is_ascii() { c as u8 } else { b'?' })
            .collect();
        self.appendBases(&ascii)
    }
    pub fn appendBases(&mut self, bases: &[u8]) -> Result<&mut Self> {
        let len = i32::try_from(bases.len())
            .map_err(|_| Failure::argument("Cannot validate bases beyond end of array."))?;
        self.appendBasesRange(bases, 0, len)
    }
    pub fn appendBasesRange(
        &mut self,
        bases: &[u8],
        offset: i32,
        length: i32,
    ) -> Result<&mut Self> {
        self.appendNullableRange(Some(bases), offset, length)
    }
    pub fn appendNullableRange(
        &mut self,
        bases: Option<&[u8]>,
        offset: i32,
        length: i32,
    ) -> Result<&mut Self> {
        self.ensure_open()?;
        if self.name.is_none() {
            return Err(Failure::state(
                "trying to add bases without starting a sequence",
            ));
        }
        let bases = bases.ok_or_else(|| Failure::argument("input bases cannot be null."))?;
        let end = offset.wrapping_add(length);
        if i64::from(end) > bases.len() as i64 {
            return Err(Failure::argument(
                "Cannot validate bases beyond end of array.",
            ));
        }
        if offset < 0 && offset < end {
            return Err(Failure::ArrayIndex(format!(
                "Index {offset} out of bounds for length {}",
                bases.len()
            )));
        }
        if offset < 0 {
            return Err(Failure::argument("the input offset cannot be negative"));
        }
        if length < 0 {
            return Err(Failure::argument("the input length must not be negative"));
        }
        let mut data = bases
            .get(offset as usize..end as usize)
            .ok_or_else(|| Failure::argument("Cannot validate bases beyond end of array."))?;
        if let Some(&invalid) = data.iter().find(|&&b| !SequenceUtil::isIUPAC(b)) {
            let c = char::from_u32(invalid as i8 as i32 as u32 & 0xffff)
                .unwrap_or(char::REPLACEMENT_CHARACTER);
            return Err(Failure::argument(format!(
                "the input sequence contains invalid base calls like: {c}"
            )));
        }
        let mut block = [0u8; 1024];
        while !data.is_empty() {
            if self.line == self.width {
                self.send(b"\n")?;
                self.line = 0;
            }
            let n = data.len().min((self.width - self.line) as usize);
            self.send(&data[..n])?;
            if let Some(digest) = self.digest.as_mut() {
                // Preserve case in the FASTA and hash the upper-case sequence.
                for chunk in data[..n].chunks(block.len()) {
                    let upper = &mut block[..chunk.len()];
                    upper.copy_from_slice(chunk);
                    upper.make_ascii_uppercase();
                    digest.update(upper);
                }
            }
            self.line += n as i32;
            data = &data[n..];
        }
        self.count = self.count.wrapping_add(i64::from(length));
        Ok(self)
    }
    pub fn addSequence(&mut self, sequence: &ReferenceSequence) -> Result<&mut Self> {
        self.startSequence(sequence.getName())?
            .appendBases(sequence.getBases())
    }
    pub fn appendSequence<'d>(
        &mut self,
        name: &str,
        description: impl Into<Option<&'d str>>,
        bases: &[u8],
    ) -> Result<&mut Self> {
        self.startSequenceWithDescription(name, description)?
            .appendBases(bases)
    }
    pub fn appendSequenceWithWidth<'d>(
        &mut self,
        name: &str,
        description: impl Into<Option<&'d str>>,
        basesPerLine: i32,
        bases: &[u8],
    ) -> Result<&mut Self> {
        self.startSequenceWithOptions(name, description, basesPerLine)?
            .appendBases(bases)
    }
    pub fn close(&mut self) -> Result<()> {
        if self.fasta.is_none() {
            return Ok(());
        }
        let result = self.close_sequence().and_then(|_| {
            if self.names.is_empty() {
                Err(Failure::state("no sequences were added to the reference"))
            } else {
                Ok(())
            }
        });
        if let Some(mut fasta) = self.fasta.take() {
            fasta.finish()?;
        }
        if let Some(mut index) = self.index.take() {
            index.flush()?;
        }
        if let Some(mut output) = self
            .dictionary
            .take()
            .and_then(SAMSequenceDictionaryCodec::intoWriter)
        {
            output.flush()?;
        }
        result
    }
    pub fn writeSingleSequenceReference<'d>(
        path: impl AsRef<Path>,
        makeIndex: bool,
        makeDict: bool,
        name: &str,
        description: impl Into<Option<&'d str>>,
        bases: &[u8],
    ) -> Result<()> {
        Self::writeSingleSequenceReferenceWithWidth(
            path,
            Self::DEFAULT_BASES_PER_LINE,
            makeIndex,
            makeDict,
            name,
            description,
            bases,
        )
    }
    pub fn writeSingleSequenceReferenceWithWidth<'d>(
        path: impl AsRef<Path>,
        basesPerLine: i32,
        makeIndex: bool,
        makeDict: bool,
        name: &str,
        description: impl Into<Option<&'d str>>,
        bases: &[u8],
    ) -> Result<()> {
        let mut writer = Builder::new()
            .setBasesPerLine(basesPerLine)
            .setFastaFile(path)
            .setMakeFaiOutput(makeIndex)
            .setMakeDictOutput(makeDict)
            .build()?;
        let result = writer.appendSequence(name, description, bases).map(|_| ());
        let close = writer.close();
        result.and(close)
    }
}
