//! Reference sequences: EQH-FASTA-SEQUENTIAL, EQH-CRAM-REFERENCE and EQH-CRAM-CONTIGS.
use crate::htsjdk::samtools::cram::build::CRAMReferenceRegion;
use crate::htsjdk::samtools::cram::r#ref::{
    CRAMLazyReferenceSource, CRAMReferenceSource, ReferenceBases, ReferenceSource,
};
use crate::htsjdk::samtools::reference::{
    FastaSequenceFile, ReferenceSequence, ReferenceSequenceFile, ReferenceSequenceFileFactory,
};
use crate::htsjdk::samtools::seekablestream::ByteArraySeekableStream;
use crate::htsjdk::samtools::util::{BlockCompressedOutputStream, GZIIndex};
use crate::htsjdk::samtools::{
    SAMException, SAMRecordError, SAMSequenceDictionary, SAMSequenceRecord,
};
use crate::testing::{rounds, Random};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

fn dictionary(sequences: &[(String, i32)]) -> SAMSequenceDictionary {
    let mut dictionary = SAMSequenceDictionary::new();
    for (name, length) in sequences {
        let record = SAMSequenceRecord::new(name, *length).unwrap();
        dictionary.addSequence(record).unwrap();
    }
    dictionary
}

/// `FastaSequenceFile.readSequence` with an array of fixed length, byte by byte. `at` is the
/// place in the file.
fn read_sequence(file: &[u8], at: &mut usize, known: Option<usize>) -> Vec<u8> {
    let end_of_line = |at: usize| matches!(file.get(at), Some(b'\n' | b'\r'));
    let mut bases = vec![0; known.unwrap_or(131_072)];
    let mut length = 0;
    while *at < file.len() {
        let line_start = end_of_line(*at);
        while end_of_line(*at) {
            *at += 1;
        }
        if *at == file.len() || (line_start && file[*at] == b'>') {
            break;
        }
        while length < bases.len() && *at < file.len() && !end_of_line(*at) {
            bases[length] = file[*at];
            length += 1;
            *at += 1;
        }
        // Character.isWhitespace
        while length > 0 && matches!(bases[length - 1], 9..=13 | 28..=32) {
            length -= 1;
        }
        if known == Some(length) {
            while *at < file.len() && !end_of_line(*at) {
                *at += 1;
            }
            break;
        }
        if length == bases.len() {
            bases.resize(2 * length, 0);
        }
    }
    bases.truncate(length);
    bases
}

impl Random {
    fn fasta(&mut self) -> Vec<u8> {
        let mut file = Vec::new();
        for i in 0..1 + self.below(4) {
            file.extend(format!(">s{i} x").bytes());
            file.extend(self.pick(&[&b"\n"[..], b"\n", b"\r\n", b"\n\n", b" \n"]));
            // Sometimes longer than the first array, or as long as the buffer of the file
            let long = self.one_in(30);
            for _ in 0..self.below(if long { 5 } else { 7 }) {
                let length = match self.below(if long { 4 } else { 1 }) {
                    0 => self.below(12),
                    1 => 131_072 - self.below(4),
                    2 => 262_144 - self.below(10),
                    _ => 512_000 - self.below(30),
                };
                let line = file.len();
                file.extend((0..length).map(|_| b"ACGT"[self.next() as usize & 3]));
                for _ in 0..self.pick(&[0, 0, 1, 3]) {
                    // White space inside a line, near its end or where an array of another
                    // length would be full
                    let place = self.pick(&[0, 0, 32_768, 65_536, 131_072, 262_144]);
                    let near_place = place > 0 && place < length;
                    let end = if near_place { line + place } else { file.len() };
                    let back = 1 + self.below(6);
                    if let Some(at) = end.checked_sub(back).filter(|&at| at >= line) {
                        file[at] = self.pick(b"  \t\x0b\x1c\x1f>\xa0\0");
                    }
                }
                file.extend(self.pick(&[
                    &b"\n"[..],
                    b"\n",
                    b"\n",
                    b"\r\n",
                    b"\r",
                    b"\n\n",
                    b" \n",
                ]));
            }
        }
        if self.one_in(3) {
            file.pop();
        }
        file
    }
}

#[test]
fn sequences_are_read_like_into_an_array() {
    let mut random = Random::new(1);
    let (mut read, mut cut, mut failed) = (0, 0, 0);
    for _ in 0..rounds(200) {
        let file = random.fasta();
        // The lengths that a dictionary would state, right or wrong
        let known = random.one_in(2).then(|| {
            let mut at = 0;
            (0..5)
                .map(|i| {
                    while file.get(at).is_some_and(|&b| b != b'\n') {
                        at += 1;
                    }
                    let right = read_sequence(&file, &mut at, None).len() as i32;
                    let wrong = random.pick(&[0, 0, 0, 1, -1, 3, -4, 40]);
                    (format!("s{i}"), (right + wrong).max(0))
                })
                .collect::<Vec<_>>()
        });
        let stream = ByteArraySeekableStream::new(file.clone());
        let list = known.as_deref().map(dictionary);
        let mut reader = FastaSequenceFile::fromStream("x", stream, list, true).unwrap();
        let text = || {
            format!(
                "{known:?} {:?}",
                String::from_utf8_lossy(&file[..file.len().min(500)])
            )
        };
        let mut at = 0;
        for i in 0..5 {
            while matches!(file.get(at), Some(b'\n' | b'\r')) {
                at += 1;
            }
            let found = reader.nextSequence();
            match file.get(at) {
                None => {
                    assert!(found.unwrap().is_none(), "{}", text());
                    break;
                }
                Some(b'>') => at += 1,
                // The last sequence was cut at the stated length.
                Some(_) => {
                    failed += 1;
                    let error = found.err().map(|e| e.to_string()).unwrap_or_default();
                    assert!(error.contains("Expected > but saw"), "{error:?} {}", text());
                    break;
                }
            }
            let name = at;
            while file.get(at).is_some_and(|b| !matches!(b, b'\n' | b'\r')) {
                at += 1;
            }
            if at == name {
                assert!(found.is_err(), "{}", text());
                break;
            }
            let length = known.as_ref().map(|known| known[i].1 as usize);
            let expected = read_sequence(&file, &mut at, length);
            let found = found.unwrap().unwrap();
            assert!(
                found.getBases() == expected,
                "{} {} {}",
                i,
                expected.len(),
                text()
            );
            assert_eq!(found.getContigIndex(), i as i32);
            read += 1;
            cut += usize::from(expected.len() > 131_072);
        }
    }
    assert!(read > 150 && cut > 2 && failed > 5, "{read} {cut} {failed}");
}

/// The bases of a sequence that cannot be decoded
const DAMAGED: &[u8] = b"damaged";

/// Sequences by name, which can change
#[derive(Clone)]
struct Fasta(Rc<RefCell<Contigs>>);
type SharedBases = Rc<RefCell<Box<[u8]>>>;
type Contigs = Vec<(&'static str, Vec<u8>)>;
impl ReferenceSequenceFile for Fasta {
    fn getSequenceDictionary(&self) -> Result<Option<&SAMSequenceDictionary>, SAMException> {
        Ok(None)
    }
    fn nextSequence(&mut self) -> Result<Option<ReferenceSequence>, SAMException> {
        unreachable!()
    }
    fn reset(&mut self) -> Result<(), SAMException> {
        unreachable!()
    }
    fn isIndexed(&self) -> bool {
        true
    }
    fn getSequence(&mut self, contig: &str) -> Result<Option<ReferenceSequence>, SAMException> {
        let list = self.0.borrow();
        match list.iter().find(|(name, _)| *name == contig) {
            Some((_, bases)) if bases == DAMAGED => Err(SAMException::withClassName(
                "java.lang.RuntimeException",
                "Invalid lookback distance found.",
            )),
            Some((name, bases)) => Ok(Some(ReferenceSequence::new(*name, 0, bases.clone()))),
            None => Err(SAMException::withMessage("no such sequence")),
        }
    }
    fn getSubsequenceAt(
        &mut self,
        _contig: &str,
        _start: i64,
        _stop: i64,
    ) -> Result<Option<ReferenceSequence>, SAMException> {
        unreachable!()
    }
    fn toString(&self) -> String {
        "x".to_owned()
    }
    fn close(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The same source, but each whole sequence is copied: `getReferenceSnapshot` is the one of the
/// trait.
struct Copies<'a>(ReferenceSource<'a>);
impl CRAMReferenceSource for Copies<'_> {
    fn getReferenceBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        try_name_variants: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        self.0.getReferenceBases(sequence, try_name_variants)
    }
    fn getReferenceBasesByRegion(
        &mut self,
        sequence: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<Vec<u8>>, String> {
        self.0.getReferenceBasesByRegion(sequence, start, length)
    }
}

/// Steps on a region with its source. Those on the source come between the lives of regions, as
/// the region borrows it.
#[derive(Clone, Debug)]
enum Step {
    Whole(i32),
    Part(i32, i32, i32),
    Embedded(i32, i32, Vec<u8>),
    /// Change a base of the region.
    Edit(usize, u8),
}

type Seen = (Result<(), String>, Option<Vec<u8>>, i32, i32, i32);

fn run(region: &mut CRAMReferenceRegion, step: &Step) -> Seen {
    let result = match step {
        Step::Whole(index) => region.fetchReferenceBases(*index),
        Step::Part(index, start, length) => {
            region.fetchReferenceBasesByRegionWithWarning(*index, *start, *length, |_| ())
        }
        Step::Embedded(index, start, bases) => {
            let set = region.setEmbeddedReferenceBases(bases.clone(), *index, *start);
            set.map_err(|error| error.to_string())
        }
        Step::Edit(at, base) => {
            if let Some(bases) = region.getCurrentReferenceBasesMut() {
                let length = bases.len().max(1);
                if let Some(place) = bases.get_mut(at % length) {
                    *place = *base;
                }
            }
            Ok(())
        }
    };
    let bases = region.getCurrentReferenceBases().map(<[u8]>::to_vec);
    let place = (
        region.getReferenceIndex(),
        region.getRegionStart(),
        region.getRegionLength(),
    );
    (result, bases, place.0, place.1, place.2)
}

#[test]
fn a_region_sees_the_bases_of_a_fresh_copy() {
    let mut random = Random::new(2);
    let (mut fine, mut failed, mut lent) = (0, 0, 0);
    for _ in 0..rounds(1000) {
        // 5 is known by a variant of its name only, 6 not at all, and 7 is an alias of 0.
        let names = ["one", "two", "chr3", "MT", "x", "chr5", "none", "alias"];
        let mut lengths = [0; 8];
        let mut content = Vec::new();
        for (name, length) in names.iter().zip(&mut lengths) {
            *length = 1 + random.below(40);
            let stored = match *name {
                "chr5" => "5",
                "none" | "alias" => continue,
                name => name,
            };
            let bases = (0..*length)
                .map(|_| random.pick(b"ACGTNacgt"))
                .collect::<Vec<_>>();
            content.push((stored, bases));
        }
        lengths[7] = lengths[0];
        let mut dictionary = SAMSequenceDictionary::new();
        for (name, length) in names.iter().zip(lengths) {
            let mut record = SAMSequenceRecord::new(name, length as i32).unwrap();
            if matches!(*name, "one" | "alias") {
                // The bases are found by the digest while they are in memory.
                record.setMd5(Some("ONE"));
            }
            dictionary.addSequence(record).unwrap();
        }
        let digest = |record: &SAMSequenceRecord| record.getSequenceName() == Some("ONE");
        assert!(!dictionary.getSequences().iter().any(digest));
        let file = Fasta(Rc::new(RefCell::new(content)));
        let fast = ReferenceSource::fromReferenceSequenceFile(file.clone());
        let plain = Copies(ReferenceSource::fromReferenceSequenceFile(file.clone()));
        let (mut fast, mut plain) = (fast, plain);
        let mut handles: Vec<[SharedBases; 2]> = Vec::new();
        let mut log = Vec::new();
        let shares = random.one_in(3);
        for _ in 0..1 + random.below(6) {
            {
                let mut a = CRAMReferenceRegion::new(&mut fast, &dictionary);
                let mut b = CRAMReferenceRegion::new(&mut plain, &dictionary);
                for _ in 0..random.below(12) {
                    let index = random.pick(&[0, 0, 0, 1, 1, 2, 3, 4, 5, 6, 7, 8, -1]);
                    let step = match random.below(8) {
                        0..=3 => Step::Whole(index),
                        4 | 5 => Step::Part(
                            index,
                            random.pick(&[0, 0, 1, 7, 39, -1]),
                            random.pick(&[1, 5, 40, 100]),
                        ),
                        6 => Step::Embedded(index, random.below(9) as i32, b"ACGTA".to_vec()),
                        _ => Step::Edit(random.below(40), b'x'),
                    };
                    let seen = [run(&mut a, &step), run(&mut b, &step)];
                    log.push(step.clone());
                    assert_eq!(seen[0], seen[1], "{log:?}");
                    if let (Step::Part(..), Some(bases)) = (&step, a.snapshot()) {
                        lent += usize::from(bases.is_lent());
                    }
                    if let (Step::Whole(index), (Ok(()), Some(bases), at, start, length)) =
                        (step, &seen[0])
                    {
                        let whole = lengths[index as usize];
                        let place = (*at, *start, *length as usize, bases.len());
                        assert_eq!(place, (index, 0, whole, whole), "{log:?}");
                    }
                    match seen[0].0 {
                        Ok(()) => fine += 1,
                        Err(_) => failed += 1,
                    }
                    if random.one_in(20) {
                        // The file changes, and a sequence that is loaded again is new.
                        let mut content = file.0.borrow_mut();
                        let at = random.below(content.len());
                        content[at].1[0] ^= 6;
                    }
                }
            }
            if shares && !handles.is_empty() && random.one_in(2) {
                // The source does not hear of this change.
                for bases in &handles[random.below(handles.len())] {
                    bases.borrow_mut()[0] ^= 1;
                }
            } else if shares {
                let index = random.pick(&[0, 1, 5, 7]);
                let record = dictionary.getSequenceByIndex(index).unwrap();
                let found = [&mut fast, &mut plain.0]
                    .map(|source| source.getSharedReferenceBases(record, true).unwrap());
                let [Some(first), Some(second)] = found else {
                    // The alias is known only while the bases are in memory.
                    assert!(found.iter().all(Option::is_none), "{log:?}");
                    continue;
                };
                handles.push([first, second]);
                let at = random.below(handles.len());
                for bases in &handles[at] {
                    // Through any handle, also an old one
                    bases.borrow_mut()[0] = b'y';
                }
                if random.one_in(2) {
                    handles.remove(at);
                }
            }
        }
    }
    assert!(
        fine > 1000 && failed > 100 && lent > 500,
        "{fine} {failed} {lent}"
    );
}

#[test]
fn a_missing_reference_is_an_illegal_argument() {
    let dictionary = dictionary(&[("chr1".to_owned(), 100)]);
    let mut source = CRAMLazyReferenceSource::new();
    let mut region = CRAMReferenceRegion::new(&mut source, &dictionary);
    let whole = region.fetchSequence(0).unwrap_err();
    let part = region.fetchRegion(0, 5, 10, |_| ()).unwrap_err();
    for error in [whole, part] {
        let error = error.get_ref().unwrap().downcast_ref();
        assert!(matches!(error, Some(SAMRecordError::IllegalArgument(_))));
    }
}

/// A FASTA file with its index, which is removed at the end
struct FastaFile {
    path: PathBuf,
    compressed: bool,
    changes: u64,
}

impl FastaFile {
    const NAMES: [&'static str; 4] = ["a", "b", "chrc", "d"];

    fn new(random: &mut Random) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let compressed = random.one_in(2);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let end = if compressed { "fa.gz" } else { "fa" };
        let name = format!("contigs-{}-{count}.{end}", process::id());
        let mut file = Self {
            path: std::env::temp_dir().join(name),
            compressed,
            changes: 0,
        };
        let bases = Self::bases(random);
        file.write(&bases, false);
        file
    }
    fn bases(random: &mut Random) -> Vec<Vec<u8>> {
        let long = random.one_in(4);
        let lengths = [0, 7, 60, if long { 130_000 } else { 200 }];
        let mut sequence = |n| (0..n).map(|_| random.pick(b"ACGTNacgtRy")).collect();
        lengths.into_iter().map(&mut sequence).collect()
    }
    fn beside(&self, end: &str) -> PathBuf {
        PathBuf::from(format!("{}{end}", self.path.display()))
    }
    /// Write the sequences into the same file, or into a new one in its place.
    fn write(&mut self, bases: &[Vec<u8>], replace: bool) {
        let (mut text, mut index) = (Vec::new(), String::new());
        for (name, bases) in Self::NAMES.iter().zip(bases) {
            text.extend(format!(">{name}\n").bytes());
            index += &format!("{name}\t{}\t{}\t50\t51\n", bases.len(), text.len());
            for line in bases.chunks(50) {
                text.extend(line);
                text.push(b'\n');
            }
        }
        if replace {
            fs::remove_file(&self.path).unwrap();
        }
        if self.compressed {
            let blocks = self.beside(".blocks");
            let mut output =
                BlockCompressedOutputStream::new(File::create(&blocks).unwrap(), Some(&blocks))
                    .unwrap();
            output.write_all(&text).unwrap();
            output.close().unwrap();
            fs::write(&self.path, fs::read(&blocks).unwrap()).unwrap();
            fs::remove_file(blocks).unwrap();
            GZIIndex::createIndex(&self.path, true).unwrap();
        } else {
            fs::write(&self.path, text).unwrap();
        }
        fs::write(self.beside(".fai"), index).unwrap();
        self.changed();
    }
    /// Two changes within one tick of the clock would look the same.
    fn changed(&mut self) {
        self.changes += 1;
        let time = UNIX_EPOCH + Duration::from_secs(self.changes);
        let file = File::options().write(true).open(&self.path).unwrap();
        file.set_modified(time).unwrap();
    }
}

impl Drop for FastaFile {
    fn drop(&mut self) {
        for path in [
            self.path.clone(),
            self.beside(".fai"),
            self.beside(".gzi"),
            self.beside(".blocks"),
        ] {
            let _ = fs::remove_file(path);
        }
    }
}

/// A source, a reader that was opened at the same time, and what the source has said so far.
struct Opened {
    source: ReferenceSource<'static>,
    reader: Box<dyn ReferenceSequenceFile>,
    said: HashMap<i32, Vec<Arc<Vec<u8>>>>,
}

/// Several sources of one file, which changes. In HTSJDK each source has the bases of its own
/// reader, or an array that it has read before.
#[test]
fn a_shared_contig_is_what_the_source_would_read() {
    let mut random = Random::new(3);
    let (mut shared, mut fresh, mut later, mut missing) = (0, 0, 0, 0);
    for _ in 0..rounds(150) {
        let mut file = FastaFile::new(&mut random);
        // `c` is found as `chrc`, and `e` not at all.
        let names = ["a", "b", "c", "d", "e"].map(|name| (name.to_owned(), 200_000));
        let dictionary = dictionary(&names);
        let mut open: Vec<Opened> = Vec::new();
        let mut held: Vec<Arc<Vec<u8>>> = Vec::new();
        for _ in 0..random.below(60) {
            match random.below(20) {
                0..=2 if open.len() < 4 => open.push(Opened {
                    source: ReferenceSource::fromPath(&file.path).unwrap(),
                    reader: ReferenceSequenceFileFactory::getReferenceSequenceFile(&file.path)
                        .unwrap(),
                    said: HashMap::new(),
                }),
                3 if !open.is_empty() => drop(open.swap_remove(random.below(open.len()))),
                4 | 5 => held.clear(),
                6 => {
                    let bases = FastaFile::bases(&mut random);
                    // With compressed blocks, a reader would mix those of both files.
                    file.write(&bases, file.compressed || random.one_in(2));
                }
                7 if !file.compressed => {
                    // The end is missing, so the readers fill it up.
                    let length = fs::metadata(&file.path).unwrap().len();
                    let short = File::options().write(true).open(&file.path).unwrap();
                    short.set_len(length - length.min(3)).unwrap();
                    file.changed();
                }
                _ if open.is_empty() => (),
                _ => {
                    let at = random.below(open.len());
                    let Opened {
                        source,
                        reader,
                        said,
                    } = &mut open[at];
                    let index = random.below(5) as i32;
                    let record = dictionary.getSequenceByIndex(index).unwrap();
                    let name = record.getSequenceName().unwrap();
                    let name = if name == "c" { "chrc" } else { name };
                    let expected = reader.getSequence(name).ok().flatten();
                    let expected = expected.map(|s| s.getBases().to_ascii_uppercase());
                    let found = source.getReferenceSnapshot(record).unwrap();
                    let Some(found) = found else {
                        assert!(expected.is_none(), "{name}");
                        missing += 1;
                        continue;
                    };
                    let said = said.entry(index).or_default();
                    if expected.as_ref() == Some(&*found) {
                        fresh += 1;
                    } else {
                        // Not from another source
                        assert!(said.iter().any(|old| Arc::ptr_eq(old, &found)), "{name}");
                        later += 1;
                    }
                    let known = held.iter().any(|other| Arc::ptr_eq(other, &found));
                    let own = said.iter().any(|old| Arc::ptr_eq(old, &found));
                    shared += usize::from(known && !own);
                    said.push(Arc::clone(&found));
                    if random.one_in(2) {
                        said.clear();
                        said.push(Arc::clone(&found));
                    }
                    held.push(found);
                }
            }
        }
    }
    let seen = (shared, fresh, later, missing);
    assert!(
        shared > 50 && fresh > 500 && later > 20 && missing > 50,
        "{seen:?}"
    );
}

/// Only a `SAMException` says that a sequence is missing. Another failure keeps its class, and no
/// other name is tried after it.
#[test]
fn a_damaged_sequence_is_not_a_missing_one() {
    let content = vec![
        ("a", DAMAGED.to_vec()),
        ("chra", b"ACGT".to_vec()),
        ("chrb", DAMAGED.to_vec()),
    ];
    let names = ["a", "b", "c"].map(|name| (name.to_owned(), 4));
    let dictionary = dictionary(&names);
    let thrown = |error: &io::Error| {
        let error = error.get_ref().unwrap();
        error.downcast_ref::<SAMException>().unwrap().toString()
    };
    let damaged = "java.lang.RuntimeException: Invalid lookback distance found.";
    let file = Fasta(Rc::new(RefCell::new(content)));
    let mut source = ReferenceSource::fromReferenceSequenceFile(file);
    let mut region = CRAMReferenceRegion::new(&mut source, &dictionary);
    for (index, whole, piece) in [
        (0, damaged, damaged),
        (
            1,
            damaged,
            "java.lang.IllegalArgumentException: Failure getting reference bases for sequence b",
        ),
        (
            2,
            "java.lang.IllegalArgumentException: A reference must be supplied (reference sequence \
             SAMSequenceRecord(name=c,length=4,dict_index=2,assembly=null,alternate_names=[]) not \
             found).",
            "java.lang.IllegalArgumentException: Failure getting reference bases for sequence c",
        ),
    ] {
        assert_eq!(thrown(&region.fetchSequence(index).unwrap_err()), whole);
        let error = region.fetchRegion(index, 0, 2, |_| ()).unwrap_err();
        assert_eq!(thrown(&error), piece);
    }
}

/// EQH-CRAM-VIEW. A contig that only its source has is lent. One that a caller can change is copied.
#[test]
fn a_region_is_lent_unless_somebody_can_change_it() {
    let content = vec![("a", b"acgtACGTnn".to_vec()), ("b", b"ggg".to_vec())];
    let file = Fasta(Rc::new(RefCell::new(content)));
    let mut source = ReferenceSource::fromReferenceSequenceFile(file);
    let dictionary = dictionary(&[("a".to_owned(), 10), ("b".to_owned(), 3)]);
    let record = dictionary.getSequenceByIndex(0).unwrap();
    let mut first = source.regionBases(record, 2, 5).unwrap().unwrap();
    let second = source.regionBases(record, 6, 100).unwrap().unwrap();
    assert!(first.is_lent() && second.is_lent() && Arc::ptr_eq(first.array(), second.array()));
    assert_eq!((&*first, first.offset()), (&b"GTACG"[..], 2));
    assert_eq!((&*second, second.offset()), (&b"GTNN"[..], 6));
    assert_eq!(&*source.regionBases(record, 9, 0).unwrap().unwrap(), b"");
    for (start, length, error) in [
        (-1, 5, "start must be >= 0"),
        (10, 0, "Requested start 10 is beyond the sequence length a"),
        (4, -1, "4 > 3"),
    ] {
        let lent = source.regionBases(record, start, length);
        assert_eq!(lent.unwrap_err(), error);
        let copy = source.getReferenceBasesByRegion(record, start, length);
        assert_eq!(copy.unwrap_err(), error);
    }

    // The first caller changes its bases, and nobody else sees that.
    first.to_mut()[0] = b'x';
    assert!(!first.is_lent());
    assert_eq!((&*first, first.offset()), (&b"xTACG"[..], 0));
    let whole = source.regionBases(record, 0, 10).unwrap().unwrap();
    assert_eq!(&*whole, b"ACGTACGTNN");

    // From here on somebody can change the bases of the source.
    let handle = source
        .getSharedReferenceBases(record, true)
        .unwrap()
        .unwrap();
    let before = source.regionBases(record, 2, 5).unwrap().unwrap();
    assert!(!before.is_lent());
    handle.borrow_mut()[2] = b'y';
    let after = source.regionBases(record, 2, 5).unwrap().unwrap();
    assert_eq!((&*before, &*after), (&b"GTACG"[..], &b"yTACG"[..]));
    assert_eq!(&*second, b"GTNN");
}

/// EQH-CRAM-VIEW. Whoever changes bases, those that a caller has got stay as they were.
#[test]
fn bases_of_a_region_never_change_for_others() {
    let mut random = Random::new(5);
    let (mut lent, mut copied) = (0, 0);
    for _ in 0..rounds(300) {
        let mut now: Vec<Vec<u8>> = (0..3)
            .map(|_| (0..30).map(|_| random.pick(b"ACGTN")).collect())
            .collect();
        let names = ["a", "b", "c"];
        let content = names.into_iter().zip(now.clone()).collect();
        let file = Fasta(Rc::new(RefCell::new(content)));
        let mut source = ReferenceSource::fromReferenceSequenceFile(file);
        let dictionary = dictionary(&names.map(|name| (name.to_owned(), 30)));
        let mut handles: [Option<SharedBases>; 3] = [None, None, None];
        let mut seen: Vec<(ReferenceBases, Vec<u8>)> = Vec::new();
        for _ in 0..30 {
            let index = random.below(3);
            let record = dictionary.getSequenceByIndex(index as i32).unwrap();
            match random.below(10) {
                0 => {
                    let bases = source.getSharedReferenceBases(record, true).unwrap();
                    handles[index] = bases;
                }
                1 | 2 => {
                    if let Some(bases) = &handles[index] {
                        let at = random.below(30);
                        bases.borrow_mut()[at] = b'y';
                        now[index][at] = b'y';
                    }
                }
                3 | 4 if !seen.is_empty() => {
                    let at = random.below(seen.len());
                    let (bases, copy) = &mut seen[at];
                    if let (Some(a), Some(b)) = (bases.to_mut().last_mut(), copy.last_mut()) {
                        (*a, *b) = (b'x', b'x');
                    }
                }
                _ => {
                    let (start, length) = (random.below(30), random.below(40));
                    let bases = source.regionBases(record, start as i32, length as i32);
                    let bases = bases.unwrap().unwrap();
                    assert_eq!(*bases, now[index][start..30.min(start + length)]);
                    assert_eq!(bases.is_lent(), handles[index].is_none());
                    *[&mut copied, &mut lent][bases.is_lent() as usize] += 1;
                    let copy = bases.to_vec();
                    seen.push((bases, copy));
                }
            }
            for (bases, copy) in &seen {
                assert_eq!(**bases, *copy);
            }
        }
    }
    assert!(lent > 500 && copied > 500, "{lent} {copied}");
}

/// A contig that comes back is read twice. A small one is read each time.
#[test]
fn a_contig_that_comes_back_stays() {
    #[derive(Clone)]
    struct Counting(Fasta, Rc<RefCell<Vec<String>>>);
    impl ReferenceSequenceFile for Counting {
        fn getSequenceDictionary(&self) -> Result<Option<&SAMSequenceDictionary>, SAMException> {
            Ok(None)
        }
        fn nextSequence(&mut self) -> Result<Option<ReferenceSequence>, SAMException> {
            unreachable!()
        }
        fn reset(&mut self) -> Result<(), SAMException> {
            unreachable!()
        }
        fn isIndexed(&self) -> bool {
            true
        }
        fn getSequence(&mut self, contig: &str) -> Result<Option<ReferenceSequence>, SAMException> {
            self.1.borrow_mut().push(contig.to_owned());
            self.0.getSequence(contig)
        }
        fn getSubsequenceAt(
            &mut self,
            _contig: &str,
            _start: i64,
            _stop: i64,
        ) -> Result<Option<ReferenceSequence>, SAMException> {
            unreachable!()
        }
        fn toString(&self) -> String {
            "x".to_owned()
        }
        fn close(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let content = vec![("a", vec![b'A'; 1 << 20]), ("b", b"ggg".to_vec())];
    let reads = Rc::new(RefCell::new(Vec::new()));
    let file = Counting(Fasta(Rc::new(RefCell::new(content))), Rc::clone(&reads));
    let mut source = ReferenceSource::fromReferenceSequenceFile(file);
    let dictionary = dictionary(&[("a".to_owned(), 1 << 20), ("b".to_owned(), 3)]);
    for i in 0..30 {
        let record = dictionary.getSequenceByIndex(i % 2).unwrap();
        let bases = source.getReferenceSnapshot(record).unwrap().unwrap();
        assert_eq!(&bases[..3], [b"AAA", b"GGG"][i as usize % 2]);
    }
    let count = |name| reads.borrow().iter().filter(|read| *read == name).count();
    assert_eq!((count("a"), count("b")), (2, 15));
}

/// Sources on several threads want the same contigs at the same time.
#[test]
fn threads_share_contigs() {
    let mut random = Random::new(4);
    for _ in 0..rounds(20) {
        let file = FastaFile::new(&mut random);
        let names = FastaFile::NAMES.map(|name| (name.to_owned(), 200_000));
        let dictionary = dictionary(&names);
        let seeds: [u64; 4] = std::array::from_fn(|_| random.next());
        let found = std::thread::scope(|scope| {
            let threads = seeds.map(|seed| {
                let (file, dictionary) = (&file, &dictionary);
                scope.spawn(move || {
                    let mut random = Random::new(seed);
                    let mut source = ReferenceSource::fromPath(&file.path).unwrap();
                    let mut last = [None, None, None, None];
                    for _ in 0..200 {
                        let index = random.below(4);
                        let record = dictionary.getSequenceByIndex(index as i32).unwrap();
                        last[index] = None;
                        last[index] = source.getReferenceSnapshot(record).unwrap();
                    }
                    last
                })
            });
            threads.map(|thread| thread.join().unwrap())
        });
        let mut reader =
            ReferenceSequenceFileFactory::getReferenceSequenceFile(&file.path).unwrap();
        for (i, name) in FastaFile::NAMES.iter().enumerate() {
            let expected = reader.getSequence(name).unwrap().unwrap();
            for bases in &found {
                let bases = bases[i].as_ref().unwrap();
                assert_eq!(**bases, expected.getBases().to_ascii_uppercase());
            }
        }
    }
}

/// EQH-CRAM-PIECES. Exercise both sides of line, piece, BGZF and transfer
/// boundaries, including the last short line and a query beyond the end.
#[test]
fn pieces_match_the_whole_contig() {
    let mut random = Random::new(103);
    for compressed in [false, true] {
        let mut file = FastaFile::new(&mut random);
        while file.compressed != compressed {
            file = FastaFile::new(&mut random);
        }
        let n = 407_113;
        let sequence: Vec<u8> = (0..n).map(|_| random.pick(b"acgtnRyZ!")).collect();
        file.write(&[sequence.clone(), b"t".to_vec()], false);
        let dictionary = dictionary(&[("a".to_owned(), n), ("b".to_owned(), 1)]);
        let a = dictionary.getSequenceByIndex(0).unwrap();
        let b = dictionary.getSequenceByIndex(1).unwrap();
        let mut source = ReferenceSource::fromPath(&file.path).unwrap();
        let whole = source.getReferenceBasesByRegion(a, 0, n).unwrap().unwrap();
        assert_eq!(whole, sequence.to_ascii_uppercase());
        source.getReferenceBasesByRegion(b, 0, 1).unwrap();
        source.simulate_pressure();
        for (start, length) in [
            (0, 0),
            (0, 1),
            (49, 3),
            (50, 100),
            (8191, 2),
            (63900, 4000),
            (128_500, 1500),
            (48, 350_000),
            (n - 1, 0),
            (n - 1, 10),
        ] {
            assert!(source.prefersPieces(a));
            let result = source.regionBases(a, start, length).unwrap().unwrap();
            assert!(!result.is_lent());
            let result = result.into_vec();
            assert_eq!(
                result,
                whole[start as usize..(start + length).min(n) as usize]
            );
            // A fallback would hold the complete contig alive.
            assert!(source.prefersPieces(a));
        }
        assert_eq!(
            source.getReferenceBasesByRegion(a, n, 0).unwrap_err(),
            format!("Requested start {n} is beyond the sequence length a")
        );
    }
}
