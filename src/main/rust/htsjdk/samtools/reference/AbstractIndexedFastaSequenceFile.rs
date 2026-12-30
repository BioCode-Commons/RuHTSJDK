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

use super::super::{util::IOUtil, Defaults, SAMException, SAMSequenceDictionary};
use super::{
    AbstractFastaSequenceFile as Metadata, FastaSequenceIndex, ReferenceSequence,
    ReferenceSequenceFile, ReferenceSequenceFileFactory as Factory,
};
use crate::htsjdk::io::{HtsPath, IOPath};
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
    // The superclass validates the dictionary before the concrete class
    // checks compression or opens its channel. Path uses lazy discovery,
    // whereas IOPath loads the explicit dictionary first.
    pub(super) fn path_metadata(
        path: &Path,
        index: &FastaSequenceIndex,
    ) -> Result<Metadata, SAMException> {
        IOUtil::assertFileIsReadable(path)
            .map_err(|e| SAMException::withMessageAndCause(e.to_string(), e))?;
        let metadata = Metadata::new(path)?;
        if let Some(dictionary) = metadata.tryGetSequenceDictionary()? {
            Self::sanityCheckDictionaryAgainstIndex(metadata.getSource(), dictionary, index)?;
        }
        Ok(metadata)
    }
    pub(super) fn explicit_metadata(
        path: &Path,
        dictionary: Option<&Path>,
        index: &FastaSequenceIndex,
    ) -> Result<Metadata, SAMException> {
        let metadata = Metadata::fromPaths(path, dictionary)?;
        IOUtil::assertFileIsReadable(path)
            .map_err(|e| SAMException::withMessageAndCause(e.to_string(), e))?;
        if let Some(dictionary) = metadata.getSequenceDictionary() {
            Self::sanityCheckDictionaryAgainstIndex(&path.to_string_lossy(), dictionary, index)?;
        }
        let source = HtsPath::new(metadata.getSource())
            .map_err(|e| SAMException::withMessage(e.to_string()))?;
        Ok(metadata.with_source(source.getURIString().to_owned()))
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
    fn read_query(
        &mut self,
        contig: &str,
        start: i64,
        stop: i64,
        target: &mut Vec<u8>,
        mut on_block: impl FnMut(i32, &mut Vec<u8>),
    ) -> Result<i32, SAMException> {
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
        if bases == 0 {
            return Err(SAMException::withMessage("/ by zero"));
        }
        if bases < 0 || width < bases {
            return Err(SAMException::withMessage("Invalid FASTA index line width"));
        }
        let capacity = ((length as i64 / bases + 2) * width)
            .min(i64::from(Defaults::NON_ZERO_BUFFER_SIZE)) as usize;
        let mut buffer = vec![0u8; capacity];
        target.reserve(length.min(capacity));
        let index = entry.getSequenceIndex();
        let mut produced = 0;
        let failure = |error| {
            SAMException::withMessageAndCause(
                format!(
                    "Unable to load {contig}({start}, {stop}) from {}",
                    self.metadata.getSource()
                ),
                error,
            )
        };
        // HTSJDK keeps the physical cursor and the destination position
        // separately. In particular, a buffer can end between CR and LF.
        let first = start.wrapping_sub(1);
        let mut file_position = (first / bases)
            .wrapping_mul(width)
            .wrapping_add(first % bases);
        while produced < length {
            let adjustment = (file_position % width - bases + 1).max(0);
            file_position = file_position.wrapping_add(adjustment);
            let offset = entry.getLocation().wrapping_add(file_position);
            // FileChannel.read rejects a negative byte position before I/O.
            // A nonpositive coordinate can still point into the FASTA header.
            if offset < 0 && self.channel.uses_file_channel() {
                return Err(SAMException::illegalArgument("Negative position"));
            }
            let count = self.channel.read_at(offset, &mut buffer).map_err(failure)?;
            // FileChannel.read returns -1 at EOF. The original resets the
            // limit against capacity, not the number of bytes read. A short
            // read can therefore expose untouched bytes from this query's
            // preceding buffer, or zeroes in a freshly allocated buffer.
            let advance = if count == 0 { -1 } else { count as i64 };
            file_position = file_position.wrapping_add(advance);
            let written = (first as i32).wrapping_add(produced as i32);
            let mut span = (bases as i32).wrapping_sub(written % bases as i32) as usize;
            let mut at = 0;
            while at < capacity && produced < length {
                let take = span.min(capacity - at).min(length - produced);
                target.extend_from_slice(&buffer[at..at + take]);
                produced += take;
                at += take + (width - bases) as usize;
                span = bases as usize;
            }
            // The consumer may drain the output, but the physical cursor,
            // total delivered length and original read buffer stay intact.
            on_block(index, target);
        }
        Ok(index)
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
        let mut bases = Vec::new();
        let index = self.read_query(contig, start, stop, &mut bases, |_, _| {})?;
        Ok(Some(ReferenceSequence::new(contig, index, bases)))
    }
    fn visit_sequence_chunks(
        &mut self,
        contig: &str,
        visit: &mut dyn FnMut(i32, &[u8]),
    ) -> Result<bool, SAMException> {
        let stop = self
            .index
            .getIndexEntry(contig)
            .map_err(SAMException::withMessage)?
            .getSize() as i32;
        self.read_query(
            contig,
            1,
            i64::from(stop),
            &mut Vec::new(),
            |index, chunk| {
                visit(index, chunk);
                chunk.clear();
            },
        )?;
        Ok(true)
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
            fn visit_sequence_chunks(
                &mut self,
                contig: &str,
                visit: &mut dyn FnMut(i32, &[u8]),
            ) -> Result<bool, SAMException> {
                self.0.visit_sequence_chunks(contig, visit)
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Bytes(Vec<u8>);
    impl Positioned for Bytes {
        fn read_at(&mut self, position: i64, output: &mut [u8]) -> io::Result<usize> {
            let remaining = self.0.get(position as usize..).unwrap_or_default();
            let n = output.len().min(remaining.len());
            output[..n].copy_from_slice(&remaining[..n]);
            Ok(n)
        }
        fn close(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn contents(data: Vec<u8>, length: usize, bases: usize, width: usize) -> Vec<u8> {
        let line = format!("one\t{length}\t0\t{bases}\t{width}\n");
        let idx = FastaSequenceIndex::fromReader(line.as_bytes()).unwrap();
        let mut reader = AbstractIndexedFastaSequenceFile::from_stream(
            Metadata::fromSource("memory", None),
            idx,
            Bytes(data),
        );
        let full = reader.getSequence("one").unwrap().unwrap();
        let mut collected = Vec::new();
        let found = reader
            .visit_sequence_chunks("one", &mut |index, bytes| {
                assert_eq!(index, full.getContigIndex());
                collected.extend_from_slice(bytes);
            })
            .unwrap();
        assert!(found);
        assert_eq!(collected, full.getBases());
        collected
    }

    #[test]
    fn crlf_split_at_the_read_limit_matches_htsjdk() {
        // HTSJDK 5.0.0 advances the file position twice after the last CR.
        let observed = contents(b"x\r\n".repeat(43_694), 43_694, 1, 3);
        assert_eq!(observed.len(), 43_694);
        assert!(observed[..43_691].iter().all(|&c| c == b'x'));
        assert_eq!(&observed[43_691..], b"\r\r\r");
    }

    #[test]
    fn short_reads_keep_the_unwritten_part_of_this_querys_buffer() {
        assert_eq!(contents(b"xy\n".to_vec(), 4, 2, 3), b"xy\0\0");
        let mut bytes = vec![b'q'; 131_072];
        bytes.extend_from_slice(b"\nz");
        let observed = contents(bytes, 131_075, 131_072, 131_073);
        assert_eq!(&observed[131_072..], b"zqq");
    }
}
