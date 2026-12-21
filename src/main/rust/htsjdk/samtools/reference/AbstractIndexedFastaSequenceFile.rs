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

//! FASTA index traversal and coordinate translation shared by plain and
//! block-compressed files. FAI offsets refer to the uncompressed byte stream.
#![allow(non_snake_case)]

use super::super::{Defaults, SAMException, SAMSequenceDictionary};
use super::{
    AbstractFastaSequenceFile as Metadata, FastaSequenceIndex, ReferenceSequence,
    ReferenceSequenceFile, ReferenceSequenceFileFactory as Factory,
};
use std::{
    io,
    path::{Path, PathBuf},
};

pub(super) trait Positioned {
    fn uses_file_channel(&self) -> bool {
        false
    }
    fn read_at(&mut self, position: i64, output: &mut [u8]) -> io::Result<usize>;
    fn close(&mut self) -> io::Result<()>;
}
pub struct AbstractIndexedFastaSequenceFile<'a> {
    metadata: Metadata,
    index: FastaSequenceIndex,
    next: usize,
    channel: Box<dyn Positioned + 'a>,
}
impl<'a> AbstractIndexedFastaSequenceFile<'a> {
    pub(super) fn create(
        metadata: Metadata,
        index: FastaSequenceIndex,
        channel: impl Positioned + 'a,
    ) -> Result<Self, SAMException> {
        if metadata.getPath().is_some() {
            if let Some(dictionary) = metadata.getSequenceDictionary() {
                Self::sanityCheckDictionaryAgainstIndex(metadata.getSource(), dictionary, &index)?;
            }
        }
        Ok(Self::from_stream(metadata, index, channel))
    }
    pub(super) fn from_stream(
        metadata: Metadata,
        index: FastaSequenceIndex,
        channel: impl Positioned + 'a,
    ) -> Self {
        Self {
            metadata,
            index,
            next: 0,
            channel: Box::new(channel),
        }
    }
    pub fn findFastaIndex(path: impl AsRef<Path>) -> Option<PathBuf> {
        let file = Factory::getFastaIndexFileName(path);
        file.exists().then_some(file)
    }
    pub fn findRequiredFastaIndexFile(path: impl AsRef<Path>) -> Result<PathBuf, SAMException> {
        let file = Factory::getFastaIndexFileName(path);
        if !file.exists() {
            return Err(SAMException::withMessage(format!(
                "{} not found.",
                file.display()
            )));
        }
        Ok(file)
    }
    pub(super) fn load_index(path: &Path) -> Result<FastaSequenceIndex, SAMException> {
        FastaSequenceIndex::open(Self::findRequiredFastaIndexFile(path)?)
            .map_err(|e| SAMException::withMessage(e.to_string()))
    }
    pub fn sanityCheckDictionaryAgainstIndex(
        source: &str,
        dictionary: &SAMSequenceDictionary,
        index: &FastaSequenceIndex,
    ) -> Result<(), SAMException> {
        if dictionary.size() != index.size() {
            return Err(SAMException::withMessage(
                "Sequence dictionary and index contain different numbers of contigs",
            ));
        }
        for (sequence, entry) in dictionary.getSequences().iter().zip(index.iterator()) {
            let name = sequence.getSequenceName().unwrap_or("null");
            if name != entry.getContig() {
                return Err(SAMException::withMessage(format!("Mismatch between sequence dictionary fasta index for {source}, sequence '{name}' != '{}'.",entry.getContig())));
            }
            if i64::from(sequence.getSequenceLength()) != entry.getSize() {
                return Err(SAMException::withMessage(format!(
                    "Index length does not match dictionary length for contig: {name}"
                )));
            }
        }
        Ok(())
    }
    pub fn getIndex(&self) -> &FastaSequenceIndex {
        &self.index
    }
    pub fn readFromPosition(&mut self, output: &mut [u8], position: i64) -> io::Result<i32> {
        let n = self.channel.read_at(position, output)?;
        Ok(if n == 0 && !output.is_empty() {
            -1
        } else {
            n as i32
        })
    }
    fn query(
        &mut self,
        contig: &str,
        start: i64,
        stop: i64,
    ) -> Result<ReferenceSequence, SAMException> {
        if start > stop.wrapping_add(1) {
            return Err(SAMException::withMessage(format!(
                "Malformed query; start point {start} lies after end point {stop}"
            )));
        }
        let entry = self
            .index
            .getIndexEntry(contig)
            .map_err(SAMException::withMessage)?;
        if stop > entry.getSize() {
            return Err(SAMException::withMessage(
                "Query asks for data past end of contig",
            ));
        }
        let length = stop
            .checked_sub(start)
            .and_then(|n| n.checked_add(1))
            .and_then(|n| i32::try_from(n).ok())
            .filter(|n| *n >= 0)
            .ok_or_else(|| {
                SAMException::withMessage("Reference query length exceeds signed 32-bit range")
            })? as usize;
        let bases = i64::from(entry.getBasesPerLine());
        let width = i64::from(entry.getBytesPerLine());
        if bases <= 0 || width < bases {
            return Err(SAMException::withMessage("Invalid FASTA index line width"));
        }
        let capacity = ((length as i64 / bases + 2) * width)
            .min(i64::from(Defaults::NON_ZERO_BUFFER_SIZE)) as usize;
        let mut buffer = vec![0u8; capacity];
        let mut target = Vec::with_capacity(length.min(capacity));
        let failure = |error| {
            SAMException::withMessageAndCause(
                format!(
                    "Unable to load {contig}({start}, {stop}) from {}",
                    self.metadata.getSource()
                ),
                error,
            )
        };
        while target.len() < length {
            let position = start
                .checked_sub(1)
                .and_then(|n| n.checked_add(target.len() as i64))
                .ok_or_else(|| SAMException::withMessage("FASTA coordinate overflow"))?;
            let column = position % bases;
            let offset = (position / bases)
                .checked_mul(width)
                .and_then(|n| n.checked_add(column))
                .and_then(|n| n.checked_add(entry.getLocation()))
                .ok_or_else(|| SAMException::withMessage("FASTA index offset overflow"))?;
            // FileChannel.read rejects a negative byte position before I/O.
            // A nonpositive coordinate can still point into the FASTA header.
            if offset < 0 && self.channel.uses_file_channel() {
                return Err(SAMException::illegalArgument("Negative position"));
            }
            let count = self.channel.read_at(offset, &mut buffer).map_err(failure)?;
            if count == 0 {
                return Err(failure(io::Error::from(io::ErrorKind::UnexpectedEof)));
            }
            // Never copy a partial terminator. The next seek is recomputed
            // from the number of actual bases copied, including on short reads.
            let mut at = 0;
            let mut span = (bases - column) as usize;
            while at < count && target.len() < length {
                let take = span.min(count - at).min(length - target.len());
                target.extend_from_slice(&buffer[at..at + take]);
                at += take + (width - bases) as usize;
                span = bases as usize;
            }
        }
        Ok(ReferenceSequence::new(
            contig,
            entry.getSequenceIndex(),
            target,
        ))
    }
}
impl ReferenceSequenceFile for AbstractIndexedFastaSequenceFile<'_> {
    fn getSequenceDictionary(&self) -> Option<&SAMSequenceDictionary> {
        self.metadata.getSequenceDictionary()
    }
    fn nextSequence(&mut self) -> Result<Option<ReferenceSequence>, SAMException> {
        let Some(entry) = self.index.iterator().as_slice().get(self.next) else {
            return Ok(None);
        };
        let name = entry.getContig().to_owned();
        self.next += 1;
        self.getSequence(&name)
    }
    fn reset(&mut self) -> Result<(), SAMException> {
        self.next = 0;
        Ok(())
    }
    fn isIndexed(&self) -> bool {
        true
    }
    fn getSequence(&mut self, contig: &str) -> Result<Option<ReferenceSequence>, SAMException> {
        let stop = self
            .index
            .getIndexEntry(contig)
            .map_err(SAMException::withMessage)?
            .getSize() as i32;
        self.getSubsequenceAt(contig, 1, i64::from(stop))
    }
    fn getSubsequenceAt(
        &mut self,
        contig: &str,
        start: i64,
        stop: i64,
    ) -> Result<Option<ReferenceSequence>, SAMException> {
        self.query(contig, start, stop).map(Some)
    }
    fn toString(&self) -> String {
        self.metadata.toString()
    }
    fn close(&mut self) -> io::Result<()> {
        self.channel.close()
    }
}

// The two concrete files share the entire query API. Only their positioned
// byte reads and construction differ.
macro_rules! indexed_reader {
    ($name:ident) => {
        impl $name<'_> {
            pub fn getIndex(&self) -> &FastaSequenceIndex {
                self.0.getIndex()
            }
            pub fn readFromPosition(
                &mut self,
                output: &mut [u8],
                position: i64,
            ) -> io::Result<i32> {
                self.0.readFromPosition(output, position)
            }
        }
        impl ReferenceSequenceFile for $name<'_> {
            fn getSequenceDictionary(&self) -> Option<&SAMSequenceDictionary> {
                self.0.getSequenceDictionary()
            }
            fn nextSequence(&mut self) -> Result<Option<super::ReferenceSequence>, SAMException> {
                self.0.nextSequence()
            }
            fn reset(&mut self) -> Result<(), SAMException> {
                self.0.reset()
            }
            fn isIndexed(&self) -> bool {
                true
            }
            fn getSequence(
                &mut self,
                contig: &str,
            ) -> Result<Option<super::ReferenceSequence>, SAMException> {
                self.0.getSequence(contig)
            }
            fn getSubsequenceAt(
                &mut self,
                contig: &str,
                start: i64,
                stop: i64,
            ) -> Result<Option<super::ReferenceSequence>, SAMException> {
                self.0.getSubsequenceAt(contig, start, stop)
            }
            fn toString(&self) -> String {
                self.0.toString()
            }
            fn close(&mut self) -> io::Result<()> {
                self.0.close()
            }
        }
    };
}
pub(super) use indexed_reader;
