/*
 * The MIT License (MIT)
 *
 * Copyright (c) 2017 Daniel Gomez-Sanchez
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

//! Scan a FASTA file once, recording uncompressed byte positions. A gzip
//! member boundary does not change the position used in the .fai file.
#![allow(non_snake_case)]

use super::super::{util::IOUtil, SAMException, SAMSequenceRecord};
use super::{FastaSequenceIndex, FastaSequenceIndexEntry, ReferenceSequenceFileFactory};
use crate::htsjdk::tribble::readers::AsciiLineReader;
use std::{io, path::Path};

pub struct FastaSequenceIndexCreator;

struct Entry {
    index: i32,
    contig: String,
    location: i64,
    bases: i32,
    terminator: i32,
    size: i64,
    short: bool,
}
impl Entry {
    fn new(
        index: i32,
        header: &str,
        first: Option<i32>,
        terminator: i32,
        location: i64,
    ) -> Result<Self, SAMException> {
        let bases = first
            .ok_or_else(|| SAMException::withMessage("Empty sequences could not be indexed"))?;
        let name = header[1..].trim_matches(|c| c <= ' ');
        Ok(Self {
            index,
            contig: SAMSequenceRecord::truncateSequenceName(name).to_owned(),
            location,
            bases,
            terminator,
            size: i64::from(bases),
            short: false,
        })
    }
    fn update(&mut self, bases: i32, terminator: i32) -> Result<(), SAMException> {
        if self.terminator != terminator {
            return Err(SAMException::withMessage(
                "Different end of line for the same sequence was found.",
            ));
        }
        // These braces are literal in the upstream String.format diagnostics.
        if bases > self.bases {
            return Err(SAMException::withMessage(
                "Sequence line for {} was longer than the expected length ({}): {}",
            ));
        }
        if bases < self.bases {
            if self.short {
                return Err(SAMException::withMessage("Only last line could have less than {} bases for '{}' sequence, but at least two are different. Last sequence line: {}"));
            }
            self.short = true;
        }
        self.size = self.size.wrapping_add(i64::from(bases));
        Ok(())
    }
    fn finish(self, index: &mut FastaSequenceIndex) -> Result<(), SAMException> {
        index
            .add(FastaSequenceIndexEntry::new(
                self.contig,
                self.location,
                self.size,
                self.bases,
                self.bases.wrapping_add(self.terminator),
                self.index,
            ))
            .map_err(SAMException::withMessage)
    }
}
impl FastaSequenceIndexCreator {
    pub fn create(fastaFile: impl AsRef<Path>, overwrite: bool) -> Result<(), SAMException> {
        let path = fastaFile.as_ref();
        let index = ReferenceSequenceFileFactory::getFastaIndexFileName(path);
        if !overwrite && index.exists() {
            return Err(SAMException::withMessage(format!(
                "Index file {} already exists for {}",
                index.display(),
                path.display()
            )));
        }
        Self::buildFromFasta(path)?
            .write(index)
            .map_err(SAMException::withCause)
    }
    /// HTSJDK's builder starts numbering entries at -1. Reading a written
    /// FAI back through FastaSequenceIndex assigns zero-based ordinals.
    pub fn buildFromFasta(fastaFile: impl AsRef<Path>) -> Result<FastaSequenceIndex, SAMException> {
        let path = fastaFile.as_ref();
        // Use the same extension dispatch and concatenated gzip handling
        // as the other HTSJDK file readers. The line reader counts decoded bytes.
        let input = IOUtil::openFileForReading(path)
            .map_err(|e| SAMException::withMessageAndCause(e.to_string(), e))?;
        let mut lines = AsciiLineReader::new(input);
        let mut previous = lines.readLine().map_err(read_error)?.ok_or_else(|| {
            SAMException::withMessage(format!("Cannot index empty file: {}", path.display()))
        })?;
        if previous.is_empty() {
            return Err(SAMException::stringIndexOutOfBounds(
                "String index out of range: 0",
            ));
        }
        if !previous.starts_with('>') {
            return Err(SAMException::withMessage(format!(
                "Wrong sequence header: {previous}"
            )));
        }
        let mut ordinal = -1i32;
        let mut location = lines.getPosition();
        let mut index = FastaSequenceIndex::new();
        let mut entry: Option<Entry> = None;
        loop {
            let before = lines.getPosition();
            let line = lines.readLine().map_err(read_error)?;
            let terminator = lines.getLineTerminatorLength();
            // The positional ASCII reader maps each source byte to one
            // UTF-16 unit, even for high bytes. Reuse its decoded offsets.
            let bases = lines.getPosition().wrapping_sub(before) as i32;
            let bases = bases.wrapping_sub(terminator);
            if previous.starts_with('>') {
                if let Some(old) = entry.take() {
                    old.finish(&mut index)?;
                }
                entry = Some(Entry::new(
                    ordinal,
                    &previous,
                    line.as_ref().map(|_| bases),
                    terminator,
                    location,
                )?);
                ordinal = ordinal.wrapping_add(1);
            } else if previous.is_empty() {
                return Err(SAMException::stringIndexOutOfBounds(
                    "String index out of range: 0",
                ));
            } else if let Some(next) = &line {
                if next.starts_with('>') {
                    location = lines.getPosition();
                } else if next.is_empty() {
                    return Err(SAMException::stringIndexOutOfBounds(
                        "String index out of range: 0",
                    ));
                } else if let Some(sequence) = entry.as_mut() {
                    sequence.update(bases, terminator)?;
                }
            }
            let Some(next) = line else { break };
            previous = next;
        }
        if let Some(last) = entry {
            last.finish(&mut index)?;
        }
        Ok(index)
    }
}

fn read_error(error: io::Error) -> SAMException {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        // The inflater reports an unfinished body with a nested error.
        // A short read_exact in the trailer has no diagnostic in the JDK.
        let message = error
            .get_ref()
            .map(|_| "Unexpected end of ZLIB input stream");
        return SAMException::withOptionalMessageAndCause(message, Some(Box::new(error)));
    }
    SAMException::withMessageAndCause(error.to_string(), error)
}
