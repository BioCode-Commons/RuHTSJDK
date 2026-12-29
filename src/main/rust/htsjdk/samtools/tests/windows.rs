//! Windows of an indexed FASTA file: EQH-FASTA-INDEXED.
use crate::htsjdk::samtools::reference::{
    BlockCompressedIndexedFastaSequenceFile, FastaSequenceIndex, FastaSequenceIndexEntry,
    IndexedFastaSequenceFile, ReferenceSequenceFile,
};
use crate::htsjdk::samtools::seekablestream::{ByteArraySeekableStream, SeekableStream};
use crate::htsjdk::samtools::util::held_messages::hold;
use crate::htsjdk::samtools::util::{
    BlockCompressedOutputStream, BlockCompressedStreamConstants as C, GZIIndex,
};
use crate::testing::{rounds, Random};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::rc::Rc;

type Thrown = &'static str;
const ARITHMETIC: Thrown = "java.lang.ArithmeticException";
const ILLEGAL: Thrown = "java.lang.IllegalArgumentException";
const OVERFLOW: Thrown = "java.nio.BufferOverflowException";
const SAM: Thrown = "htsjdk.samtools.SAMException";

/// `java.nio.ByteBuffer`
struct Buffer {
    bytes: Vec<u8>,
    position: i64,
    limit: i64,
}
impl Buffer {
    fn new(capacity: i64) -> Self {
        Self {
            bytes: vec![0; capacity as usize],
            position: 0,
            limit: capacity,
        }
    }
    fn set_limit(&mut self, limit: i64) -> Result<(), Thrown> {
        if !(0..=self.bytes.len() as i64).contains(&limit) {
            return Err(ILLEGAL);
        }
        self.limit = limit;
        self.position = self.position.min(limit);
        Ok(())
    }
    fn set_position(&mut self, position: i64) -> Result<(), Thrown> {
        if !(0..=self.limit).contains(&position) {
            return Err(ILLEGAL);
        }
        self.position = position;
        Ok(())
    }
    fn flip(&mut self) {
        (self.position, self.limit) = (0, self.position);
    }
    fn rest(&mut self) -> &mut [u8] {
        &mut self.bytes[self.position as usize..self.limit as usize]
    }
}

/// `BlockCompressedInputStream`
struct Blocks {
    /// Address and content
    blocks: Vec<(i64, Vec<u8>)>,
    gzi: GZIIndex,
    /// The number of the current block. Behind the last one there are empty blocks.
    current: Option<usize>,
    offset: usize,
    next: usize,
}
impl Blocks {
    fn length(&self) -> usize {
        let block = self.current.and_then(|i| self.blocks.get(i));
        block.map_or(0, |block| block.1.len())
    }
    fn load(&mut self) {
        self.current = Some(self.next);
        self.next = (self.next + 1).min(self.blocks.len());
        self.offset = 0;
    }
    fn available(&mut self) -> usize {
        if self.current.is_none() || self.offset == self.length() {
            self.load();
        }
        self.length() - self.offset
    }
    fn is_at_end(&self) -> bool {
        let last = self.blocks.len() - 1;
        let empty_end = self.current == last.checked_sub(1) && self.blocks[last].1.is_empty();
        self.next > last || empty_end
    }
    fn seek(&mut self, block: usize, within: usize) -> Result<(), Thrown> {
        let available = if self.current == Some(block) {
            self.length()
        } else {
            self.next = block;
            self.load();
            self.available()
        };
        if within > available || within == available && !self.is_at_end() {
            return Err(SAM);
        }
        self.offset = within;
        Ok(())
    }
    /// `getFilePointer`
    fn place(&self) -> (usize, usize) {
        match self.current {
            None => (0, 0),
            Some(i) if self.offset > 0 && self.offset == self.length() => (i + 1, 0),
            Some(i) => (i, self.offset),
        }
    }
    fn read(&mut self, bytes: &mut [u8]) -> i64 {
        let mut n = 0;
        while n < bytes.len() {
            let available = self.available();
            if available == 0 {
                return if n == 0 { -1 } else { n as i64 };
            }
            let length = available.min(bytes.len() - n);
            let block = &self.blocks[self.current.unwrap()].1;
            bytes[n..n + length].copy_from_slice(&block[self.offset..self.offset + length]);
            (self.offset, n) = (self.offset + length, n + length);
        }
        n as i64
    }
}

enum File {
    Plain(Vec<u8>),
    Compressed(Blocks),
}
impl File {
    /// `readFromPosition`
    fn read_from(&mut self, buffer: &mut Buffer, position: i64) -> Result<i64, Thrown> {
        match self {
            Self::Plain(bytes) => {
                let from = usize::try_from(position).map_err(|_| ILLEGAL)?;
                let source = bytes.get(from..).unwrap_or_default();
                if source.is_empty() {
                    return Ok(-1);
                }
                let rest = buffer.rest();
                let n = source.len().min(rest.len());
                rest[..n].copy_from_slice(&source[..n]);
                buffer.position += n as i64;
                Ok(n as i64)
            }
            Self::Compressed(stream) => {
                let old = stream.place();
                let result = Self::read_compressed(stream, buffer, position);
                stream.seek(old.0, old.1)?;
                result
            }
        }
    }
    fn read_compressed(
        stream: &mut Blocks,
        buffer: &mut Buffer,
        position: i64,
    ) -> Result<i64, Thrown> {
        let pointer = stream.gzi.getVirtualOffsetForSeek(position);
        let pointer = pointer.map_err(|_| ILLEGAL)?;
        // The index can point to the end of the file.
        let address = |i: usize| stream.blocks.get(i).map(|block| block.0);
        let block = (0..stream.blocks.len()).find(|&i| address(i) == Some(pointer >> 16));
        let block = block.unwrap_or(stream.blocks.len());
        stream.seek(block, (pointer & 0xffff) as usize)?;
        let mut array = vec![0; buffer.rest().len()];
        let n = stream.read(&mut array);
        buffer.rest().copy_from_slice(&array);
        buffer.position = buffer.limit;
        Ok(n)
    }

    /// `AbstractIndexedFastaSequenceFile.getSubsequenceAt`. Counts what happens in the reads
    /// after the first one: a read that begins in a line end, one behind the end of the file with
    /// another one after it, and bytes that are used although they were not read, for a plain and
    /// for a compressed file.
    fn window(
        &mut self,
        entry: &FastaSequenceIndexEntry,
        start: i64,
        stop: i64,
        seen: &mut [usize; 4],
    ) -> Result<Vec<u8>, Thrown> {
        if start > stop + 1 || stop > entry.getSize() {
            return Err(SAM);
        }
        let length = stop - start + 1;
        let bases = i64::from(entry.getBasesPerLine());
        let width = i64::from(entry.getBytesPerLine());
        let line_end = width - bases;
        let line = (start - 1).checked_div(bases).ok_or(ARITHMETIC)?;
        let mut offset = line * width + (start - 1) % bases;
        let capacity = ((length / bases + 2) * width).min(131_072);
        let mut buffer = Buffer::new(capacity);
        let mut target = Vec::new();
        let mut events = [0; 4];
        let mut last = 0;
        while (target.len() as i64) < length {
            let later = usize::from(!target.is_empty());
            let column = offset.checked_rem(width).ok_or(ARITHMETIC)?;
            offset += (column - bases + 1).max(0);
            events[0] += later * usize::from(column >= bases);
            let count = self.read_from(&mut buffer, entry.getLocation() + offset)?;
            offset += count;
            events[1] += usize::from(last == -1);
            last = count;
            buffer.flip();
            let done = target.len() as i64;
            let span = (bases - (start - 1 + done) % bases).min(length - done);
            buffer.set_limit(buffer.position + span.min(capacity))?;
            while buffer.position < buffer.limit {
                target.extend_from_slice(buffer.rest());
                if target.len() as i64 > length {
                    return Err(OVERFLOW);
                }
                buffer.position = buffer.limit;
                let span = bases.min(length - target.len() as i64);
                buffer.set_limit((buffer.position + span + line_end).min(capacity))?;
                buffer.set_position((buffer.position + line_end).min(capacity))?;
            }
            if buffer.position - line_end > count {
                events[if matches!(self, Self::Plain(_)) { 2 } else { 3 }] += later;
            }
            buffer.flip();
        }
        for (sum, n) in seen.iter_mut().zip(events) {
            *sum += n;
        }
        Ok(target)
    }
}

/// A stream whose position can be seen while a reader has it
struct Watched(ByteArraySeekableStream, Rc<Cell<i64>>);
impl SeekableStream for Watched {
    fn length(&self) -> io::Result<i64> {
        self.0.length()
    }
    fn position(&self) -> io::Result<i64> {
        self.0.position()
    }
    fn seek(&mut self, position: i64) -> io::Result<()> {
        self.0.seek(position)?;
        self.1.set(position);
        Ok(())
    }
    fn close(&mut self) -> io::Result<()> {
        self.0.close()
    }
    fn eof(&self) -> io::Result<bool> {
        self.0.eof()
    }
    fn getSource(&self) -> Option<&str> {
        self.0.getSource()
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        self.0.mark_slot()
    }
    fn readNullable(
        &mut self,
        buffer: Option<&mut [u8]>,
        offset: i32,
        length: i32,
    ) -> io::Result<i32> {
        let result = self.0.readNullable(buffer, offset, length);
        self.1.set(self.0.position()?);
        result
    }
}

impl Random {
    /// A file and its index, which can be wrong
    fn indexed_fasta(&mut self, long: Option<usize>) -> (Vec<u8>, Vec<FastaSequenceIndexEntry>) {
        let (mut file, mut entries) = (Vec::new(), Vec::new());
        let end = self.pick(&[&b"\n"[..], b"\n", b"\r\n", b" \n"]);
        for i in 0..if long.is_some() { 1 } else { 1 + self.below(3) } {
            file.extend(format!(">s{i}").bytes());
            file.extend(end);
            let location = file.len() as i64;
            let bases = 1 + self.below(12);
            let size = match long {
                Some(_) => 300_000 + self.below(20_000),
                None => self.below(70),
            };
            for at in 0..size {
                if at > 0 && at % bases == 0 {
                    file.extend(end);
                }
                file.push(b"ACGT"[self.next() as usize & 3]);
            }
            file.extend(end);
            let width = bases + end.len();
            let mut numbers = [location, size as i64, bases as i64, width as i64];
            if long.is_none() && self.one_in(3) {
                let at = self.below(4);
                let wrong = self.pick(&[-3, -2, -1, 1, 1, 2, 5, 60]);
                numbers[at] = (numbers[at] + wrong).max(0);
            }
            if long.is_none() && self.one_in(12) {
                // Lines that overlap
                numbers[3] = self.below(bases) as i64;
            }
            let [location, size, bases, width] = numbers;
            entries.push(FastaSequenceIndexEntry::new(
                format!("s{i}"),
                location,
                size,
                bases as i32,
                width as i32,
                i as i32,
            ));
        }
        if let Some(kind) = long {
            // Whole; the second read ends early; or the second one starts at the end of the file.
            let first = entries[0].getLocation() as usize;
            let cut = [
                file.len(),
                140_000 + self.below(50_000),
                first + self.below(100_000),
            ];
            file.truncate(cut[kind]);
        } else if self.one_in(3) {
            file.truncate(file.len() - self.below(4));
        }
        (file, entries)
    }

    /// The file in blocks, some of them empty
    fn blocks(&mut self, file: &[u8]) -> (Vec<u8>, Vec<(i64, Vec<u8>)>) {
        let (mut bytes, mut blocks) = (Vec::new(), Vec::new());
        let most = self.pick(&[20, 100, 60_000]).max(file.len() / 50);
        let holes = file.len() < 1000;
        let mut at = 0;
        while at < file.len() {
            let n = match holes && self.one_in(4) {
                true => 0,
                false => 1 + self.below(most.min(60_000)),
            };
            let part = &file[at..file.len().min(at + n)];
            at += part.len();
            blocks.push((bytes.len() as i64, part.to_vec()));
            let mut member = Vec::new();
            let stream = BlockCompressedOutputStream::withCompressionLevel(&mut member, None, 1);
            let mut stream = stream.unwrap();
            stream.write_all(part).unwrap();
            stream.close().unwrap();
            drop(stream);
            if !part.is_empty() {
                member.truncate(member.len() - C::EMPTY_GZIP_BLOCK.len());
            }
            bytes.extend(member);
        }
        if !self.one_in(4) {
            blocks.push((bytes.len() as i64, Vec::new()));
            bytes.extend(C::EMPTY_GZIP_BLOCK);
        }
        (bytes, blocks)
    }
}

#[test]
fn windows_are_read_like_into_a_byte_buffer() {
    type Indexed = IndexedFastaSequenceFile<'static>;
    type Compressed = BlockCompressedIndexedFastaSequenceFile<'static>;
    let mut random = Random::new(1);
    let paths = ["fa", "fa.gz"].map(|kind| {
        let name = format!("windows-{}.{kind}", std::process::id());
        std::env::temp_dir().join(name)
    });
    // Warnings about wrong bases
    let held = hold();
    let (mut fine, mut other, mut after, mut empties, mut seen) = (0, 0, 0, 0, [0; 4]);
    let mut thrown = BTreeMap::new();
    for round in 0..rounds(120) {
        // Only these need more than one read for a window.
        let long = (round % 40 == 0).then_some(round / 40 % 3);
        let (file, entries) = random.indexed_fasta(long);
        let (bytes, blocks) = random.blocks(&file);
        std::fs::write(&paths[0], &file).unwrap();
        std::fs::write(&paths[1], &bytes).unwrap();
        let index = || {
            let mut index = FastaSequenceIndex::new();
            for entry in &entries {
                index.add(entry.clone()).unwrap();
            }
            index
        };
        let gzi = || GZIIndex::buildIndex(&paths[1]).unwrap();
        let place = Rc::new(Cell::new(0));
        let plain = Watched(
            ByteArraySeekableStream::new(file.clone()),
            Rc::clone(&place),
        );
        let stream = ByteArraySeekableStream::new(bytes);
        let mut readers: [Box<dyn ReferenceSequenceFile>; 4] = [
            Box::new(Indexed::withIndex(&paths[0], index()).unwrap()),
            Box::new(IndexedFastaSequenceFile::fromStream(
                "x",
                plain,
                index(),
                None,
            )),
            Box::new(Compressed::withIndexes(&paths[1], index(), gzi()).unwrap()),
            Box::new(Compressed::fromStream("x", stream, index(), None, gzi())),
        ];
        let mut models = [0, 1, 2, 3].map(|i| match i {
            0 | 1 => File::Plain(file.clone()),
            _ => File::Compressed(Blocks {
                blocks: blocks.clone(),
                gzi: gzi(),
                current: None,
                offset: 0,
                next: 0,
            }),
        });
        let mut failed = [false; 4];
        let mut next = 0;
        // Windows that start at the first empty block. The index does not go further.
        let whole = blocks.iter().take_while(|block| !block.1.is_empty());
        let before: usize = whole.map(|block| block.1.len()).sum();
        let lines = entries.iter().enumerate().filter_map(|(at, entry)| {
            let relative = before as i64 - entry.getLocation();
            let bases = i64::from(entry.getBasesPerLine());
            let width = i64::from(entry.getBytesPerLine()).max(1);
            let start = relative / width * bases + relative % width + 1;
            let fits = relative % width < bases && (3..entry.getSize()).contains(&start);
            fits.then_some((at, start))
        });
        let empty: Vec<_> = lines.collect();
        let mut then = Vec::new();
        for window in 0..if long.is_some() { 4 } else { 20 } {
            let mut from_empty = false;
            // The iterator over the sequences does not hear of the windows.
            let in_turn = long.is_none() && window > 2 && random.one_in(6);
            let (at, start, stop) = if long.is_some() {
                // The second read begins at a line end if the first one begins in this column.
                let bases = i64::from(entries[0].getBasesPerLine());
                let width = i64::from(entries[0].getBytesPerLine());
                let column = (bases - 131_072).rem_euclid(width);
                let start = 1 + if window % 2 == 0 {
                    column
                } else {
                    random.below(1000) as i64
                };
                // Two reads or three
                let two = 250_000 / width * bases;
                (
                    0,
                    start,
                    if window < 2 {
                        two
                    } else {
                        entries[0].getSize()
                    },
                )
            } else if in_turn {
                next += 1;
                let size = entries.get(next - 1).map_or(0, |entry| entry.getSize());
                (next - 1, 1, size)
            } else if let Some(window) = then.pop() {
                from_empty = then.is_empty();
                window
            } else if !empty.is_empty() && (window == 0 || random.one_in(8)) {
                // The first two windows read up to the empty block, the third one from there. A
                // reader goes back to its first block after the first window.
                let (at, start) = random.pick(&empty);
                then = vec![(at, start, start), (at, start - 2, start - 1)];
                (at, start - 2, start - 1)
            } else {
                let at = random.below(entries.len());
                let size = entries[at].getSize();
                let start = 1 + random.below(size as usize + 1) as i64;
                let start = random.pick(&[start, start, start, start, 1, 0, -2, size]);
                let length = random.below((size - start).max(0) as usize + 2) as i64;
                let more = random.pick(&[0, 0, 0, 0, 0, -1, 1]);
                (at, start, start + length - 1 + more)
            };
            for (i, (reader, model)) in readers.iter_mut().zip(&mut models).enumerate() {
                let what = || {
                    let lines = entries.iter().map(|entry| {
                        let line = (entry.getBasesPerLine(), entry.getBytesPerLine());
                        (entry.getLocation(), entry.getSize(), line)
                    });
                    let lines: Vec<_> = lines.collect();
                    let parts: Vec<_> = blocks.iter().map(|block| block.1.len()).collect();
                    let text = String::from_utf8_lossy(&file[..file.len().min(300)]);
                    format!("reader {i}, s{at}:{start}-{stop}, {lines:?}, {parts:?}, {text:?}")
                };
                let found = if in_turn {
                    reader.nextSequence()
                } else {
                    reader.getSubsequenceAt(&format!("s{at}"), start, stop)
                };
                let Some(entry) = entries.get(at) else {
                    assert!(found.unwrap().is_none());
                    continue;
                };
                let expected = model.window(entry, start, stop, &mut seen);
                let found = found.map(|found| found.unwrap().getBases().to_vec());
                let found = found.map_err(|e| e.getClassName());
                assert_eq!(place.get(), 0, "{}", what());
                // A stream that is no file refuses a negative place in its own way.
                if i == 1 && expected == Err(ILLEGAL) {
                    assert!(found.is_err(), "{}", what());
                    continue;
                }
                assert!(
                    found == expected,
                    "{}\nfailed before: {}\nfound {:.300}\nexpected {:.300}",
                    what(),
                    failed[i],
                    format!("{found:?}"),
                    format!("{expected:?}")
                );
                match expected {
                    Ok(bases) => {
                        fine += 1;
                        after += usize::from(failed[i]);
                        empties += usize::from(from_empty && i == 2 && !failed[i]);
                        other += usize::from(!bases.iter().all(|b| b"ACGT".contains(b)));
                    }
                    Err(class) => {
                        failed[i] = true;
                        *thrown.entry(class).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    drop(held.take());
    for path in paths {
        std::fs::remove_file(path).unwrap();
    }
    let counts = [fine, other, after, empties].into_iter().chain(seen);
    let least = [1000, 100, 100, 10, 5, 2, 5, 2];
    let counts: Vec<_> = counts.collect();
    assert!(
        counts.iter().zip(least).all(|(n, least)| *n > least),
        "{counts:?}"
    );
    assert!(
        thrown.len() == 4 && thrown.values().all(|&n| n > 5),
        "{thrown:?}"
    );
}
