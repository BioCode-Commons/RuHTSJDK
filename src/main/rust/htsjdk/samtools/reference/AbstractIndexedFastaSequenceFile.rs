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

use super::super::{
    util::{heap_limit, RuntimeIOException},
    Defaults, FileTruncatedException, SAMException, SAMFormatException, SAMSequenceDictionary,
};
use super::{
    AbstractFastaSequenceFile as Metadata, ContigIdentity, FastaSequenceIndex, FileIdentity,
    ReferenceSequence, ReferenceSequenceFile, ReferenceSequenceFileFactory as Factory,
    SMALL_CONTIG,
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
    /// The open file, unless a read can depend on the reads before it.
    fn identity(&self) -> Option<FileIdentity> {
        None
    }
    fn close(&mut self) -> io::Result<()>;
}

// For a negative line terminator HTSJDK's spans overlap. Work out which
// transfer fails without indexing the input with a negative offset. Each
// span consumes at least one base, even after the target has filled.
fn overlapping_spans(
    first: i64,
    length: i64,
    capacity: i64,
    bases: i64,
    width: i64,
) -> SAMException {
    let overlap = bases - width;
    let mut end = (bases - first % bases).min(capacity).min(length);
    let mut remaining = length - end;
    loop {
        let limit = (end + remaining.min(bases) - overlap).min(capacity);
        if limit < 0 {
            return SAMException::illegalArgument(format!("newLimit < 0: ({limit} < 0)"));
        }
        let start = end.min(limit) - overlap;
        if start < 0 {
            return SAMException::illegalArgument(format!("newPosition < 0: ({start} < 0)"));
        }
        remaining -= limit - start;
        if remaining < 0 {
            return SAMException::classOnly("java.nio.BufferOverflowException");
        }
        end = limit;
    }
}

/// The correction in HTSJDK is right for line ends of one byte. It first goes wrong
/// where a multiple of the buffer size falls into a longer one.
const SHIFTED: &str = concat!(
    "has line ends of two bytes (CR LF). HTSJDK, and so Picard, computes wrong positions in such ",
    "a file, with 60 bases per line from about 1.9 million bases of a contig on. The same wrong ",
    "bases are used here. Convert the line ends to LF and index the file again to get correct ",
    "results."
);

/// Whether a byte can stand between the last base of a line and the next line. samtools counts
/// white space at the end of a line as part of the line end.
fn is_line_end(byte: &u8) -> bool {
    matches!(byte, 9..=13 | 28..=32)
}

/// Whether a line end or the start of a header is among the bases.
fn holds_other_text(bases: &[u8]) -> bool {
    // Letters have this bit, the three bytes do not. This is faster than a search.
    let common = bases.iter().fold(b'@', |common, byte| common & byte);
    common == 0 && memchr::memchr3(b'\r', b'\n', b'>', bases).is_some()
}

/// Takes the index of a contig and its next bases.
type Visitor<'v> = dyn FnMut(i32, &[u8]) + 'v;

/// An exception of the block reader that is no IOException. Java wraps only those.
fn unchecked(error: io::Error) -> Result<SAMException, io::Error> {
    error
        .downcast::<SAMException>()
        .or_else(|e| e.downcast::<FileTruncatedException>().map(Into::into))
        .or_else(|e| e.downcast::<SAMFormatException>().map(Into::into))
        .or_else(|e| e.downcast::<RuntimeIOException>().map(Into::into))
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
            if let Some(dictionary) = metadata.getSequenceDictionary()? {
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
            let class = "java.io.FileNotFoundException";
            let message = format!("{} not found.", file.display());
            return Err(SAMException::withClassName(class, message));
        }
        Ok(file)
    }
    pub(super) fn load_index(path: &Path) -> Result<FastaSequenceIndex, SAMException> {
        FastaSequenceIndex::open(Self::findRequiredFastaIndexFile(path)?).map_err(|e| {
            match e.downcast() {
                Ok(exception) => exception,
                Err(e) => SAMException::withMessage(e.to_string()),
            }
        })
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
    // Equivalence: EQH-FASTA-INDEXED
    /// With `visit` the bases go there, as many at a time as one read gives, and the result has
    /// none.
    fn query(
        &mut self,
        contig: &str,
        start: i64,
        stop: i64,
        mut visit: Option<&mut Visitor<'_>>,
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
        if bases == 0 || width == 0 && length != 0 {
            return Err(SAMException::withClassName(
                "java.lang.ArithmeticException",
                "/ by zero",
            ));
        }
        if bases < 0 || width < 0 {
            return Err(SAMException::withMessage("Invalid FASTA index line width"));
        }
        if length == 0 {
            return Ok(ReferenceSequence::new(
                contig,
                entry.getSequenceIndex(),
                Vec::new(),
            ));
        }
        heap_limit::check(length).map_err(|e| {
            e.downcast()
                .unwrap_or_else(|e| SAMException::withMessage(e.to_string()))
        })?;
        let capacity = ((length as i64 / bases + 2) * width)
            .min(i64::from(Defaults::NON_ZERO_BUFFER_SIZE)) as usize;
        let mut buffer = vec![0u8; capacity];
        let mut target = Vec::with_capacity(match visit {
            Some(_) => length.min(capacity),
            None => length,
        });
        let mut produced = 0;
        let first = start
            .checked_sub(1)
            .ok_or_else(|| SAMException::withMessage("FASTA coordinate overflow"))?;
        let mut relative = (first / bases)
            .wrapping_mul(width)
            .wrapping_add(first % bases);
        let failure = |error: io::Error, source: &str| {
            unchecked(error).unwrap_or_else(|error| {
                SAMException::withMessageAndCause(
                    format!("Unable to load {contig}({start}, {stop}) from {source}"),
                    error,
                )
            })
        };
        // Skipped bytes that are no line end, or copied ones that belong to no base.
        let mut misplaced = false;
        while produced < length {
            // HTSJDK advances the file offset by the read count, independently
            // of how many bases were copied. Keep its correction even for CRLF.
            // It is right for a terminator of one byte only.
            let behind = relative % width - bases;
            relative = relative.wrapping_add((behind + 1).max(0));
            let shifted = behind >= 0 && relative % width != 0;
            let offset = entry.getLocation().wrapping_add(relative);
            if offset < 0 && self.channel.uses_file_channel() {
                return Err(SAMException::illegalArgument("Negative position"));
            }
            let count = self
                .channel
                .read_at(offset, &mut buffer)
                .map_err(|e| failure(e, self.metadata.getSource()))?;
            if width < bases {
                return Err(overlapping_spans(
                    first,
                    length as i64,
                    capacity as i64,
                    bases,
                    width,
                ));
            }
            relative = relative.wrapping_add(if count == 0 { -1 } else { count as i64 });

            // The limit of each transfer is set from capacity, even on a
            // short read. A plain channel leaves the unread suffix intact.
            // A block-compressed channel supplies zeroes for that suffix.
            let column = first.wrapping_add(produced as i64) % bases;
            let terminator = (width - bases) as usize;
            let mut at = 0;
            let mut span = (bases - column) as usize;
            let known = target.len();
            while at < capacity && produced < length {
                let take = span.min(capacity - at).min(length - produced);
                target.extend_from_slice(&buffer[at..at + take]);
                produced += take;
                at += take;
                // Java adds these as int before it cuts the sum to the size of the buffer.
                let limit = (at + (length - produced).min(bases as usize) + terminator) as i32;
                if limit < 0 {
                    let message = format!("newLimit < 0: ({limit} < 0)");
                    return Err(SAMException::illegalArgument(message));
                }
                if produced < length && take == span {
                    let skipped = buffer.get(at..(at + terminator).min(count));
                    misplaced |= !skipped.unwrap_or_default().iter().all(is_line_end);
                }
                at += terminator;
                span = bases as usize;
                // Whole lines behind which more bases are wanted, with LF at the end: the same in
                // a simpler loop. The first other line goes on above.
                let lines = (length - produced).saturating_sub(1) / span;
                if terminator == 1 && at < count {
                    let lines = buffer[at..count].chunks_exact(span + 1).take(lines);
                    for line in lines.take_while(|line| line[span] == b'\n') {
                        target.extend_from_slice(&line[..span]);
                        produced += span;
                        at += span + 1;
                    }
                }
            }
            // Here the bases are still in the cache of the processor.
            misplaced |= holds_other_text(&target[known..]);
            // A short final read is normal unless a requested base fell
            // beyond it. The last terminator is never part of the result.
            if at.saturating_sub(terminator) > count {
                self.metadata
                    .warn_incomplete("is shorter than its index states");
            } else if shifted {
                self.metadata.warn_incomplete(SHIFTED);
            }
            if let Some(visit) = &mut visit {
                visit(entry.getSequenceIndex(), &target);
                target.clear();
            }
        }
        if misplaced {
            self.metadata.warn_incomplete(
                "does not match its index. Line ends or parts of a header were read as bases.",
            );
        }
        Ok(ReferenceSequence::new(
            contig,
            entry.getSequenceIndex(),
            target,
        ))
    }
}
impl ReferenceSequenceFile for AbstractIndexedFastaSequenceFile<'_> {
    fn getSequenceDictionary(&self) -> Result<Option<&SAMSequenceDictionary>, SAMException> {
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
        self.query(contig, start, stop, None).map(Some)
    }
    // Equivalence: EQH-FASTA-INDEXED
    fn visit_sequence_chunks(
        &mut self,
        contig: &str,
        visit: &mut dyn FnMut(i32, &[u8]),
    ) -> Result<bool, SAMException> {
        let entry = self.index.getIndexEntry(contig);
        let stop = entry.map_err(SAMException::withMessage)?.getSize() as i32;
        self.query(contig, 1, i64::from(stop), Some(visit))?;
        Ok(true)
    }
    fn contig_identity(&self, contig: &str) -> Option<ContigIdentity> {
        if self.metadata.is_incomplete() {
            return None;
        }
        let entry = self.index.getIndexEntry(contig).ok()?;
        if entry.getSize() < SMALL_CONTIG as i64 {
            return None;
        }
        Some(ContigIdentity::new(self.channel.identity()?, entry))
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
            fn getSequenceDictionary(
                &self,
            ) -> Result<Option<&SAMSequenceDictionary>, SAMException> {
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
            fn contig_identity(&self, contig: &str) -> Option<super::ContigIdentity> {
                self.0.contig_identity(contig)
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
    use super::{super::IndexedFastaSequenceFile, *};
    use crate::htsjdk::samtools::{
        seekablestream::SeekableMemoryStream, util::held_messages::hold,
    };

    // samtools counts a blank or a tab before LF as part of the line end.
    #[test]
    fn white_space_can_end_a_line() {
        for (file, warnings) in [
            (">r\nACG \nTAC \n", 0),
            (">r\nACG\t\nTAC\t\n", 0),
            (">r\nACG\r\nTAC\r\n", 0),
            (">r\nACGT\nTACT\n", 1),
        ] {
            let index = FastaSequenceIndex::fromReader(&b"r\t6\t3\t3\t5\n"[..]).unwrap();
            let stream = SeekableMemoryStream::new(file.as_bytes().to_vec(), "memory");
            let mut reader = IndexedFastaSequenceFile::fromStream("memory", stream, index, None);
            let held = hold();
            let bases = reader.getSequence("r").unwrap().unwrap();
            assert_eq!(bases.getBases(), b"ACGTAC", "{file:?}");
            assert_eq!(held.take().len(), warnings, "{file:?}");
        }
    }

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
        // Each name is warned of once, so it is not the one of the other test.
        let mut reader = AbstractIndexedFastaSequenceFile::from_stream(
            Metadata::fromSource("bytes", None),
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

    /// Lines of ten bases, whose reads fail from some place on
    struct Failing(usize);
    impl Positioned for Failing {
        fn read_at(&mut self, position: i64, output: &mut [u8]) -> io::Result<usize> {
            for (byte, at) in output.iter_mut().zip(position as usize..) {
                *byte = if at % 11 == 10 { b'\n' } else { b'A' };
            }
            match position as usize + output.len() > self.0 {
                true => Err(io::Error::other("damaged")),
                false => Ok(output.len()),
            }
        }
        fn close(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pieces_of_a_contig_end_in_its_error() {
        let index = "one\t400000\t0\t10\t11\nnone\t0\t0\t10\t11\n";
        for (limit, pieces) in [(usize::MAX, 4), (300_000, 2), (1000, 0)] {
            let index = FastaSequenceIndex::fromReader(index.as_bytes()).unwrap();
            let metadata = Metadata::fromSource("failing", None);
            let mut reader =
                AbstractIndexedFastaSequenceFile::from_stream(metadata, index, Failing(limit));
            for name in ["one", "none", "absent"] {
                let whole = reader.getSequence(name).map_err(|e| e.to_string());
                let (mut seen, mut bases) = (0, Vec::new());
                let found = reader.visit_sequence_chunks(name, &mut |_, piece| {
                    seen += 1;
                    bases.extend_from_slice(piece);
                });
                match (whole, found.map_err(|e| e.to_string())) {
                    (Ok(whole), Ok(found)) => {
                        assert!(found);
                        assert_eq!(bases, whole.unwrap().getBases());
                    }
                    (whole, found) => assert_eq!(whole.err(), found.err()),
                }
                assert_eq!(seen, if name == "one" { pieces } else { 0 }, "{name}");
            }
        }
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
