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

use super::super::{
    util::{GzipReader, IOUtil},
    SAMException, SAMSequenceRecord,
};
use super::{FastaSequenceIndex, FastaSequenceIndexEntry, ReferenceSequenceFileFactory};
use crate::htsjdk::samtools::util::java_trim;
use crate::htsjdk::tribble::readers::AsciiLineReader;
use std::{fs::File, io::Read, path::Path};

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
        first: Option<&str>,
        terminator: i32,
        location: i64,
    ) -> Result<Self, SAMException> {
        let line = first
            .ok_or_else(|| SAMException::withMessage("Empty sequences could not be indexed"))?;
        let name = java_trim(&header[1..]);
        let bases = line.encode_utf16().count() as i32;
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
    fn update(&mut self, line: &str, terminator: i32) -> Result<(), SAMException> {
        if self.terminator != terminator {
            return Err(SAMException::withMessage(
                "Different end of line for the same sequence was found.",
            ));
        }
        let bases = line.encode_utf16().count() as i32;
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
        let opening = |e| {
            let message = format!("Error opening file: {}", path.display());
            SAMException::withMessageAndCause(message, e)
        };
        let file = File::open(path)
            .map_err(IOUtil::unopened(path))
            .map_err(opening)?;
        let input: Box<dyn Read> = if [".gz", ".gzip", ".bfq"]
            .iter()
            .any(|ext| path.to_string_lossy().ends_with(*ext))
        {
            let input = GzipReader::from_read(file, Some(path)).map_err(opening)?;
            Box::new(input.joined(512_000))
        } else {
            Box::new(file)
        };
        let mut lines = AsciiLineReader::new(input);
        let mut previous = lines
            .readLine()
            .map_err(SAMException::withCause)?
            .ok_or_else(|| {
                SAMException::withMessage(format!("Cannot index empty file: {}", path.display()))
            })?;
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
            let line = lines.readLine().map_err(SAMException::withCause)?;
            if previous.starts_with('>') {
                if let Some(old) = entry.take() {
                    old.finish(&mut index)?;
                }
                entry = Some(Entry::new(
                    ordinal,
                    &previous,
                    line.as_deref(),
                    lines.getLineTerminatorLength(),
                    location,
                )?);
                ordinal = ordinal.wrapping_add(1);
            } else if previous.is_empty() {
                return Err(SAMException::withMessage("String index out of range: 0"));
            } else if let Some(next) = &line {
                if next.starts_with('>') {
                    location = lines.getPosition();
                } else if next.is_empty() {
                    return Err(SAMException::withMessage("String index out of range: 0"));
                } else if let Some(sequence) = entry.as_mut() {
                    sequence.update(next, lines.getLineTerminatorLength())?;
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
