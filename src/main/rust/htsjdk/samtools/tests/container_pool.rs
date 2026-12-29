//! Containers of CRAM files that jobs of the pool make: EQH-CRAM-POOL.
use super::containers::{header, Source};
use crate::htsjdk::samtools::cram::build::{old_sequences, Habits};
use crate::htsjdk::samtools::cram::compression::{ExternalCompressor, TrialCompressor};
use crate::htsjdk::samtools::cram::r#ref::CRAMReferenceSource;
use crate::htsjdk::samtools::cram::structure::block::BlockCompressionMethod as Method;
use crate::htsjdk::samtools::cram::structure::CRAMCompressionProfile::{FAST, NORMAL};
use crate::htsjdk::samtools::cram::structure::{CRAMEncodingStrategy, CompressorCache};
use crate::htsjdk::samtools::util::held_messages::{hold, HeldMessage};
use crate::htsjdk::samtools::util::{parallelism, Log};
use crate::htsjdk::samtools::{
    BAMRecordCodec, CRAMBAIIndexer, CRAMCRAIIndexer, CRAMContainerStreamWriter, CRAMIndexer,
    SAMFileHeader, SAMReadGroupRecord, SAMRecord, SAMSequenceRecord, SAMTagValue,
    ValidationStringency,
};
use crate::testing::{rounds, Random};
use std::collections::{BTreeMap, VecDeque};
use std::{cell::RefCell, io, rc::Rc, sync::Arc};

/// How a source treats its contigs
#[derive(Clone, Copy, Debug)]
enum Mood {
    Reliable,
    /// It lacks this contig.
    Lost(i32),
    /// The request with this number fails, counted for each contig.
    Fails(usize),
    /// It gives other bases each time, and now and then too few.
    Changes,
    /// It gives only the bases for a record, for some requests after some others.
    Pieces,
}

/// A request for a contig or a part of it, and its answer
type Request = (i32, Option<(i32, i32)>, Result<Option<String>, String>);

struct Moody<'a> {
    source: &'a Source,
    mood: Mood,
    /// Whether a contig that is not there is an error of the source
    strict: bool,
    counts: [usize; 2],
    requests: Rc<RefCell<Vec<Request>>>,
}
impl Moody<'_> {
    fn answer(
        &mut self,
        sequence: &SAMSequenceRecord,
        part: Option<(i32, i32)>,
    ) -> Result<Option<Vec<u8>>, String> {
        let contig = sequence.getSequenceIndex();
        let count = &mut self.counts[contig as usize];
        let number = std::mem::replace(count, *count + 1);
        let missing = match self.mood {
            Mood::Lost(lost) => lost == contig,
            Mood::Fails(at) => at == number,
            Mood::Reliable | Mood::Changes | Mood::Pieces => false,
        };
        let mut source = self.source;
        let answer = if missing {
            Log::getInstance("Moody").warn([format!("request {number} for {contig}")]);
            match self.strict {
                true => Err(format!("request {number} failed")),
                false => Ok(None),
            }
        } else {
            let bases = match part {
                None => source.getReferenceBases(sequence, true),
                // Damaged records can end before their start.
                Some((start, length)) => {
                    source.getReferenceBasesByRegion(sequence, start, length.max(0))
                }
            };
            let mut bases = bases.unwrap().unwrap();
            if matches!(self.mood, Mood::Changes) && !bases.is_empty() {
                let place = number * 7 % bases.len();
                bases[place] = b"ACGT"[number % 4];
                if number % 9 == 8 {
                    bases.truncate(place);
                }
            }
            Ok(Some(bases))
        };
        let text = |bases: &Vec<u8>| String::from_utf8(bases.clone()).unwrap();
        let shown = answer.as_ref().map(|bases| bases.as_ref().map(text));
        let request = (contig, part, shown.map_err(String::clone));
        self.requests.borrow_mut().push(request);
        answer
    }
}
impl CRAMReferenceSource for Moody<'_> {
    fn getReferenceBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        _: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        self.answer(sequence, None)
    }
    fn prefersPieces(&mut self, sequence: &SAMSequenceRecord) -> bool {
        let count = self.counts[sequence.getSequenceIndex() as usize];
        matches!(self.mood, Mood::Pieces) && count % 40 > 9
    }
    fn recordBases(&mut self, sequence: &SAMSequenceRecord, record: &SAMRecord) -> Option<Vec<u8>> {
        let start = record.getAlignmentStart().checked_sub(1)?;
        let part = (start, record.reference_span()?);
        let prefers = self.prefersPieces(sequence);
        prefers.then(|| self.answer(sequence, Some(part)).unwrap())?
    }
    fn getReferenceBasesByRegion(
        &mut self,
        sequence: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<Vec<u8>>, String> {
        self.answer(sequence, Some((start, length)))
    }
}

/// Keeps what comes until it is full
#[derive(Clone)]
struct Output {
    bytes: Rc<RefCell<Vec<u8>>>,
    size: usize,
}
impl Output {
    fn new(size: usize) -> Self {
        Self {
            bytes: Rc::default(),
            size,
        }
    }
}
impl io::Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut bytes = self.bytes.borrow_mut();
        let count = data.len().min(self.size - bytes.len());
        bytes.extend_from_slice(&data[..count]);
        match count {
            0 if !data.is_empty() => Err(io::Error::other("full")),
            _ => Ok(count),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Make a field unusual. The factory refuses some of them, and CRAM changes others.
fn spoil(record: &mut SAMRecord, random: &mut Random) {
    let text = |text: &str| SAMTagValue::from(text.to_owned());
    match random.below(22) {
        0 => record.setReadName(""),
        1 => record.setReadName("n".repeat(random.pick(&[254, 255, 300])).as_str()),
        2 => record.setReadName(random.pick(&["a b", "a\tb", "\u{e9}"])),
        3 => record.setAlignmentStart(random.pick(&[0, 1, 280, 100_000])),
        4 => record.setCigarString(random.pick(&["*", "7M", "0M5S", "5H", "3I2S", "400M"])),
        5 => record.setReadBases(random.pick(&[&b"ACG"[..], b"", b"AC*T"]).to_vec()),
        6 => record.setReadBases(vec![200; 9]),
        7 => record.setBaseQualities(Some(vec![3; random.below(5)])),
        8 => record.setBaseQualities(Some(vec![
            random.pick(&[93, 94, 200]);
            record.getReadLength() as usize
        ])),
        9 => record.setBaseQualities(None),
        10 => record.setFlags(random.pick(&[0, 4, 1, 5, 9, 2048])),
        11 => record.setReferenceIndex(random.pick(&[-1, 0, 1])).unwrap(),
        12 => record.setMateReferenceIndex(random.pick(&[-1, 1])).unwrap(),
        13 => record.setAttribute("RG", text("other")).unwrap(),
        14 => record.setAttribute("RG", text("g")).unwrap(),
        15 => record.setAttribute("NM", text("x")).unwrap(),
        16 => record.setAttribute("NM", SAMTagValue::Integer(3)).unwrap(),
        17 => record.setAttribute("MD", text("5A1")).unwrap(),
        18 => record.setAttribute("XZ", text("\u{e9}")).unwrap(),
        19 => record.setAttribute("XF", SAMTagValue::Float(0.5)).unwrap(),
        20 => record
            .setAttribute(
                "XB",
                SAMTagValue::ByteArray(vec![1; random.below(200)].into()),
            )
            .unwrap(),
        _ => record
            .setAttribute("SA", SAMTagValue::Character(b'c'.into()))
            .unwrap(),
    }
}

struct Run {
    records: Vec<SAMRecord>,
    /// Records whose names change when so many others have been written
    edits: Vec<Option<usize>>,
    strategy: CRAMEncodingStrategy,
    index: usize,
    size: usize,
    mood: Mood,
    strict: bool,
    /// Whether the caller goes on after an error
    obstinate: bool,
}

#[derive(PartialEq)]
struct Outcome {
    file: Vec<u8>,
    index: Vec<u8>,
    /// With the numbers of the records
    errors: Vec<(usize, String)>,
    requests: Vec<Request>,
    /// About the reference
    warnings: Vec<String>,
}
impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (file, index) = (self.file.len(), self.index.len());
        let (errors, requests) = (&self.errors, self.requests.len());
        write!(
            f,
            "{file} and {index} bytes, {requests} requests, {errors:?}, "
        )?;
        write!(f, "{:?}", self.warnings)
    }
}

/// Without habits there is no pool.
fn run(run: &Run, header: &Arc<SAMFileHeader>, source: &Source, habits: Option<Habits>) -> Outcome {
    let (file, index) = (Output::new(run.size), Output::new(usize::MAX));
    let held = hold();
    let indexer: Option<Box<dyn CRAMIndexer>> = match run.index {
        0 => None,
        1 => Some(Box::new(
            CRAMBAIIndexer::new(index.clone(), header).unwrap(),
        )),
        _ => Some(Box::new(
            CRAMCRAIIndexer::new(index.clone(), header).unwrap(),
        )),
    };
    let mut given = Moody {
        source,
        mood: run.mood,
        strict: run.strict,
        counts: [0; 2],
        requests: Rc::default(),
    };
    let requests = given.requests.clone();
    let writer = CRAMContainerStreamWriter::withEncodingStrategy(
        run.strategy.clone(),
        &mut given,
        header,
        file.clone(),
        indexer,
        None,
    );
    let writer = writer.unwrap();
    let mut writer = match habits {
        Some(habits) => writer.with_habits(habits),
        None => writer.without_pool(),
    };
    let pool = habits.is_some() && parallelism::threads() > 1;
    assert_eq!(writer.has_pool(), pool);
    // Without the header the records come to a full output.
    let _ = writer.writeHeader();
    let mut errors = Vec::new();
    let mut shared: Vec<(usize, Rc<RefCell<SAMRecord>>)> = Vec::new();
    for (i, record) in run.records.iter().enumerate() {
        let record = record.clone();
        let result = if let Some(later) = run.edits[i] {
            let record = Rc::new(RefCell::new(record));
            shared.push((i + later, record.clone()));
            writer.writeAlignment(record)
        } else {
            writer.writeAlignmentOwned(record)
        };
        errors.extend(result.err().map(|e| (i, e.to_string())));
        if !errors.is_empty() && !run.obstinate {
            break;
        }
        for (_, record) in shared.extract_if(.., |(edit, _)| *edit <= i) {
            record.borrow_mut().setReadName("edited");
        }
    }
    if errors.is_empty() || run.obstinate {
        let result = writer.finish(true);
        errors.extend(result.err().map(|e| (run.records.len(), e.to_string())));
    }
    drop(writer);
    let messages = held.take();
    // Without the level and the time
    let lines = messages.iter().map(HeldMessage::text);
    let lines = lines.filter_map(|line| line.splitn(3, '\t').nth(2));
    let names = ["Moody", "CRAMReferenceRegion", "Slice"];
    let warnings = lines.filter(|line| names.iter().any(|name| line.starts_with(name)));
    Outcome {
        file: file.bytes.take(),
        index: index.bytes.take(),
        errors,
        requests: requests.take(),
        warnings: warnings.map(str::to_owned).collect(),
    }
}

#[test]
fn the_pool_does_not_change_a_cram_file() {
    let mut random = Random::new(1);
    // Complete files, refused records, full outputs
    let mut seen = [0; 3];
    for round in 0..rounds(150) {
        let source = Source::new(&mut random);
        let mut header = Arc::into_inner(header()).unwrap();
        header.addReadGroup(SAMReadGroupRecord::new("g")).unwrap();
        let header = Arc::new(header);
        let count = random.pick(&[0, 3, 30, 150, 400]);
        let place = |i: usize| match i * 3 / count {
            // Every third time the contigs are not in order.
            contig if round.is_multiple_of(3) => (contig + i % 7 / 5) % 3,
            contig => contig,
        };
        let odd = random.pick(&[0, 0, 300, 25]);
        let mut records = Vec::new();
        for i in 0..count {
            let mut record = random.placed(&header, &source, place(i), i, false);
            if odd > 0 && random.one_in(odd) {
                spoil(&mut record, &mut random);
            }
            records.push(record);
        }
        let share = random.pick(&[0, 1, 9]);
        let edits = records.iter().map(|_| {
            let shared = share > 0 && random.one_in(share);
            shared.then(|| random.pick(&[0, 1, 5, usize::MAX / 2]))
        });
        let edits = edits.collect();

        let profile = if round % 24 == 0 { NORMAL } else { FAST };
        let mut strategy = profile.toStrategy();
        let minimum = random.pick(&[1, 4, 20]);
        let reads = minimum + random.below(20) as i32;
        strategy
            .setMinimumSingleReferenceSliceSize(minimum)
            .unwrap();
        strategy.setReadsPerSlice(reads).unwrap();
        strategy
            .setSlicesPerContainer(1 + random.below(3) as i32)
            .unwrap();
        strategy.setStoreNM(random.one_in(2));
        strategy.setStoreMD(random.one_in(2));
        let mut test = Run {
            records,
            edits,
            strategy,
            index: random.below(3),
            size: usize::MAX,
            obstinate: random.one_in(2),
            mood: match random.below(16) {
                0 | 1 => Mood::Lost(random.pick(&[0, 1])),
                2 => Mood::Fails(0),
                3 => Mood::Fails(1),
                4..=6 => Mood::Fails(random.below(30)),
                7 | 8 => Mood::Changes,
                9 | 10 => Mood::Pieces,
                _ => Mood::Reliable,
            },
            strict: random.one_in(2),
        };
        let one = run(&test, &header, &source, None);
        seen[usize::from(!one.errors.is_empty())] += 1;
        let give_back = random.one_in(4).then(|| 1 + random.below(3));
        for early in [None, Some(true), Some(false)] {
            let habits = Habits {
                early,
                give_back,
                copies: early.map(|early| if early { 0 } else { 300 }),
            };
            let pool = run(&test, &header, &source, Some(habits));
            assert!(pool == one, "round {round}, {habits:?}: {pool} for {one}");
        }

        // Now the output is full, before or after an error of the input. A pool notices it later,
        // but only the source can tell what it has done since then.
        test.obstinate = false;
        test.size = random.below(one.file.len());
        let one = run(&test, &header, &source, None);
        let [(noticed, error)] = &one.errors[..] else {
            panic!("round {round}: {one}");
        };
        seen[2] += usize::from(error == "full");
        for early in [None, Some(true), Some(false)] {
            let habits = Habits {
                early,
                give_back,
                copies: early.map(|early| if early { 0 } else { 300 }),
            };
            let mut pool = run(&test, &header, &source, Some(habits));
            if error == "full" {
                pool.requests.truncate(one.requests.len());
                for (number, _) in &mut pool.errors {
                    assert!(*number >= *noticed, "round {round}, {habits:?}");
                    *number = *noticed;
                }
            }
            assert!(pool == one, "round {round}, {habits:?}: {pool} for {one}");
        }
    }
    assert!(seen.iter().all(|&n| n >= rounds(20)), "{seen:?}");
}

/// The calling thread compresses for others while it waits, and others for it.
#[cfg(feature = "scoped-cram-bzip2")]
#[test]
fn an_encoder_of_the_calling_thread_reaches_its_containers() {
    use crate::htsjdk::samtools::cram::{
        compression::BZIP2ExternalCompressor, structure::CRAMCompressionProfile::ARCHIVE,
    };
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    fn fast(data: &[u8]) -> Vec<u8> {
        CALLS.fetch_add(1, Relaxed);
        let level = bzip2::Compression::fast();
        let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), level);
        io::Write::write_all(&mut encoder, data).unwrap();
        encoder.finish().unwrap()
    }
    let mut random = Random::new(3);
    let source = Source::new(&mut random);
    let header = header();
    let records: Vec<_> = (0..600)
        .map(|i| random.placed(&header, &source, i / 300, i, false))
        .collect();
    let mut strategy = ARCHIVE.toStrategy();
    strategy.setMinimumSingleReferenceSliceSize(20).unwrap();
    strategy.setReadsPerSlice(50).unwrap();
    let test = Run {
        edits: vec![None; records.len()],
        records,
        strategy,
        index: 0,
        size: usize::MAX,
        obstinate: false,
        mood: Mood::Reliable,
        strict: true,
    };
    let habits = Habits {
        early: Some(false),
        give_back: None,
        copies: None,
    };
    let calls = || CALLS.swap(0, Relaxed);
    let plain = run(&test, &header, &source, None);
    assert!(run(&test, &header, &source, Some(habits)) == plain);
    assert_eq!(calls(), 0);
    let scoped = |habits| {
        BZIP2ExternalCompressor::with_encoder(fast, || run(&test, &header, &source, habits))
    };
    let one = scoped(None);
    assert!(one.errors.is_empty() && one.file != plain.file && calls() > 0);
    let pool = scoped(Some(habits));
    assert!(pool == one && calls() > 0);
    assert!(run(&test, &header, &source, Some(habits)) == plain);
    assert_eq!(calls(), 0);
}

/// What is wrong with a record of a BAM file.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Damage {
    None,
    /// A good tag, and one that ends too early
    CutTag,
    /// A good tag, and one of an unknown kind
    OddTag,
    /// The CIGAR should be in the tag CG, which has a text.
    LongCigar,
    /// It is there, but too short for this tag.
    ShortCigar,
    /// It has an operator that does not exist.
    Cigar,
    /// It ends behind the reference. Only STRICT fails.
    FarCigar,
    /// Its length is more than the record.
    Name,
    /// The record ends in the bases.
    Bases,
    /// The record ends in the qualities.
    Qualities,
}
use Damage::{Bases, CutTag, FarCigar, LongCigar, Name, OddTag, Qualities, ShortCigar};
const DAMAGES: [Damage; 10] = [
    Damage::None,
    CutTag,
    OddTag,
    LongCigar,
    ShortCigar,
    Damage::Cigar,
    FarCigar,
    Name,
    Bases,
    Qualities,
];

/// As a program gets it from a reader that has not looked at its variable part.
fn from_bam(
    record: &SAMRecord,
    header: &Arc<SAMFileHeader>,
    damage: Damage,
    policy: ValidationStringency,
) -> SAMRecord {
    let mut bytes = Vec::new();
    let mut codec = BAMRecordCodec::new(header.clone());
    codec.encodeTo(&mut record.clone(), &mut bytes).unwrap();
    let number = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let length = number(20);
    let cigar = 36 + usize::from(bytes[12]);
    let bases = cigar + 4 * usize::from(bytes[16]);
    match damage {
        Damage::None => (),
        CutTag => bytes.extend(b"XYZA\0XXi\x01"),
        OddTag => bytes.extend(b"XYZA\0XXq\x01"),
        LongCigar | ShortCigar => {
            let words = bytes[cigar..bases].to_vec();
            let tag = match damage {
                LongCigar => b"CGZx\0".to_vec(),
                _ => {
                    let count = (words.len() as u32 / 4).to_le_bytes();
                    [&b"CGBI"[..], &count, &words].concat()
                }
            };
            bytes.extend(tag);
            let stand_in = [(length as u32) << 4 | 4, 20 << 4 | 3].map(u32::to_le_bytes);
            bytes.splice(cigar..bases, stand_in.concat());
            bytes[16] = 2;
        }
        Damage::Cigar => bytes[cigar] |= 15,
        FarCigar => {
            let end = |word: u32| [(20_000 << 4) | 2, word, 0].map(u32::to_le_bytes);
            let last = u32::from_le_bytes(bytes[bases - 4..bases].try_into().unwrap());
            let words = end(last)[..2].concat();
            bytes.splice(bases - 4..bases, words);
            bytes[16] += 1;
        }
        Name => bytes[12] = 255,
        Bases => bytes.truncate(bases + length / 4),
        Qualities => bytes.truncate(bases + length.div_ceil(2) + length / 2),
    }
    let size = bytes.len() as i32 - 4;
    bytes[..4].copy_from_slice(&size.to_le_bytes());
    let mut record = codec.decodeFrom(&bytes[..]).unwrap().unwrap();
    record.setValidationStringency(policy);
    record.intoReaderRecord().unwrap()
}

type Change = fn(&mut SAMRecord);
/// What a program does with a record before it writes it, without looking at a failure.
const CHANGES: [(&str, Change); 13] = [
    ("nothing", |_| ()),
    ("state", |r| {
        r.setTransientAttribute("x", None);
    }),
    ("CIGAR", |r| r.setCigarString("*")),
    ("no place", |r| {
        r.setReadUnmappedFlag(true);
        r.setAlignmentStart(0);
        r.setReferenceIndex(-1).unwrap();
        r.setCigarString("*");
    }),
    ("name", |r| r.setReadName("new")),
    ("bases", |r| {
        r.setReadBases(vec![b'A'; r.getReadLength() as usize])
    }),
    ("qualities", |r| {
        r.setBaseQualities(vec![7; r.getReadLength() as usize]);
    }),
    ("flags", |r| r.setDuplicateReadFlag(true)),
    ("quality", |r| r.setMappingQuality(3)),
    ("a tag", |r| {
        let _ = r.setAttribute("XY", SAMTagValue::from("B".to_owned()));
    }),
    // These take the error away, as in Java.
    ("asked for a tag", |r| {
        let _ = r.getAttribute("XY");
    }),
    ("asked for the CIGAR", |r| {
        let _ = r.getCigar();
        r.setTransientAttribute("x", None);
    }),
    // This does not.
    ("asked for errors", |r| {
        r.hasPendingError();
        r.setTransientAttribute("x", None);
    }),
];

type Getter = fn(&SAMRecord) -> String;
/// Those that can fail
const GETTERS: [Getter; 7] = [
    |r| format!("{:?}", r.getCigar()),
    |r| format!("{:?}", r.tryGetBinaryAttributes()),
    |r| format!("{:?}", r.getAttribute("XY")),
    |r| format!("{:?}", r.tryGetReadName()),
    |r| format!("{:?}", r.tryGetReadBases()),
    |r| format!("{:?}", r.tryGetBaseQualities()),
    |r| format!("{:?}", r.getReadGroup()),
];

#[test]
fn a_question_for_errors_takes_none_away() {
    let mut random = Random::new(4);
    let source = Source::new(&mut random);
    let header = header();
    let good = random.placed(&header, &source, 0, 1, false);
    let mut pending = Vec::new();
    for policy in [ValidationStringency::STRICT, ValidationStringency::SILENT] {
        for damage in DAMAGES {
            let record = || from_bam(&good, &header, damage, policy);
            let has_error = record().hasPendingError();
            if has_error {
                pending.push((policy, damage));
            }
            for first in GETTERS {
                for second in GETTERS {
                    let (plain, asked) = (record(), record());
                    let answers = [has_error; 2];
                    assert_eq!([(); 2].map(|()| asked.hasPendingError()), answers);
                    // These don't tell of an error, so they have to leave it, too.
                    asked.getCigarString();
                    asked.getBinaryAttributes();
                    for getter in [first, second, first] {
                        assert_eq!(getter(&asked), getter(&plain), "{damage:?}, {policy:?}");
                    }
                }
                let record = record();
                let twice = [first(&record), first(&record)];
                assert!(has_error || twice[0] == twice[1], "{damage:?}: {twice:?}");
            }
        }
    }
    // Damaged lengths move the place of the tags.
    let strict = DAMAGES.into_iter().filter(|&damage| damage != Damage::None);
    let silent = strict.clone();
    let silent = silent.filter(|&damage| damage != Damage::Cigar && damage != FarCigar);
    let all = strict.map(|damage| (ValidationStringency::STRICT, damage));
    let all = all.chain(silent.map(|damage| (ValidationStringency::SILENT, damage)));
    let all: Vec<_> = all.collect();
    assert_eq!(pending, all);
}

#[test]
fn an_encoder_ahead_leaves_errors_and_messages() {
    let mut random = Random::new(5);
    let source = Source::new(&mut random);
    let header = header();
    let good = random.placed(&header, &source, 0, 1, false);
    let policies = [
        ValidationStringency::STRICT,
        ValidationStringency::LENIENT,
        ValidationStringency::SILENT,
    ];
    // Records that are left to their turn, those that are encoded, and other failures
    let mut seen = [0; 3];
    for policy in policies {
        for damage in DAMAGES {
            let record = || from_bam(&good, &header, damage, policy);
            let (asked, plain) = (record(), record());
            let pending = asked.hasPendingError();
            let mut bytes = Vec::new();
            let ahead = BAMRecordCodec::encode_ahead(&asked, &mut bytes);
            let case = format!("{damage:?}, {policy:?}");
            assert_eq!(asked.hasPendingError(), pending, "{case}");
            let mut expected = Vec::new();
            let encoded = BAMRecordCodec::encode_mate_spill(&plain, &mut expected, &mut false);
            match (ahead, encoded) {
                (Ok(false), _) => {
                    assert!(pending && bytes.is_empty(), "{case}");
                    // It fails as if nobody had tried.
                    let text = |r: SAMRecord| GETTERS.map(|getter| getter(&r));
                    assert_eq!(text(asked), text(record()), "{case}");
                    seen[0] += 1;
                }
                (Ok(true), Ok(())) => {
                    assert!(!pending && bytes == expected, "{case}");
                    seen[1] += 1;
                }
                (Err(ahead), Err(encoded)) => {
                    assert!(!pending, "{case}");
                    assert_eq!(ahead.to_string(), encoded.to_string(), "{case}");
                    seen[2] += 1;
                }
                (ahead, encoded) => panic!("{case}: {ahead:?} for {encoded:?}"),
            }
        }
    }
    assert!(seen.iter().all(|&n| n > 0), "{seen:?}");
}

#[test]
fn a_damaged_record_fails_in_the_pool_as_without_it() {
    let mut random = Random::new(3);
    let source = Source::new(&mut random);
    let header = header();
    let good: Vec<_> = (0..9)
        .map(|i| random.placed(&header, &source, 0, i, false))
        .collect();
    let mut strategy = FAST.toStrategy();
    strategy.setMinimumSingleReferenceSliceSize(3).unwrap();
    strategy.setReadsPerSlice(3).unwrap();
    // By damage: complete files and refused records
    let mut seen = [[0; 2]; DAMAGES.len()];
    let policies = [
        ValidationStringency::STRICT,
        ValidationStringency::LENIENT,
        ValidationStringency::SILENT,
    ];
    for (kind, damage) in DAMAGES.into_iter().enumerate() {
        for (name, change) in CHANGES {
            for policy in policies {
                // The first and the last record of a container, or a middle one with others behind
                // it in the same container and in the next one
                for places in [&[3][..], &[5], &[4, 5, 8]] {
                    let records = good.iter().enumerate().map(|(i, record)| {
                        let bad = places.contains(&i);
                        let damage = if bad { damage } else { Damage::None };
                        let mut record = from_bam(record, &header, damage, policy);
                        if bad || i % 4 == 0 {
                            change(&mut record);
                        }
                        record
                    });
                    let mut test = Run {
                        records: records.collect(),
                        edits: vec![None; good.len()],
                        strategy: strategy.clone(),
                        index: 0,
                        size: usize::MAX,
                        mood: Mood::Reliable,
                        strict: false,
                        obstinate: places.len() > 1,
                    };
                    let one = run(&test, &header, &source, None);
                    seen[kind][usize::from(!one.errors.is_empty())] += 1;
                    for shared in [false, true] {
                        if shared {
                            test.edits.fill(Some(usize::MAX / 2));
                        }
                        let pool = run(&test, &header, &source, Some(Habits::default()));
                        let case = format!("{damage:?}, {name}, {policy:?}, {places:?}, {shared}");
                        assert!(pool == one, "{case}: {pool} for {one}");
                    }
                }
            }
        }
    }
    let all = CHANGES.len() * policies.len() * 3;
    let refused = seen.map(|[_, refused]| refused);
    // One of the changes makes a CIGAR that the factory refuses.
    let usual = policies.len() * 3;
    assert_eq!(refused[0], usual);
    let damaged = &refused[1..];
    assert!(
        damaged.iter().all(|&n| usual <= n && n <= all),
        "{refused:?} of {all}"
    );
}

#[test]
fn a_change_of_the_settings_ends_the_pool() {
    let mut random = Random::new(2);
    let (source, header) = (Source::new(&mut random), header());
    let records: Vec<_> = (0..200)
        .map(|i| random.placed(&header, &source, 0, i, false))
        .collect();
    let write = |pool: bool| {
        let mut strategy = FAST.toStrategy();
        strategy.setMinimumSingleReferenceSliceSize(9).unwrap();
        strategy.setReadsPerSlice(9).unwrap();
        let (output, mut given) = (Output::new(usize::MAX), &source);
        let writer = CRAMContainerStreamWriter::withEncodingStrategy(
            strategy,
            &mut given,
            &header,
            output.clone(),
            None,
            None,
        );
        let mut writer = writer.unwrap();
        if !pool {
            writer = writer.without_pool();
        }
        writer.writeHeader().unwrap();
        for (i, record) in records.iter().enumerate() {
            if i == 100 {
                writer.getEncodingStrategyMut().setStoreMD(true);
                assert!(!writer.has_pool());
            }
            writer.writeAlignmentOwned(record.clone()).unwrap();
        }
        writer.finish(true).unwrap();
        drop(writer);
        output.bytes.take()
    };
    assert!(write(true) == write(false));
}

#[test]
fn a_trial_with_a_plan_chooses_the_same_block() {
    let mut random = Random::new(3);
    // Blocks for which one codec was enough, and those with all of them
    let mut seen = [0; 2];
    for _ in 0..rounds(20) {
        let mut cache = CompressorCache::new();
        let codecs = [(Method::GZIP, 5), (Method::RANSNx16, 0), (Method::RAW, -1)];
        let candidates = codecs.map(|(method, arg)| cache.getCompressorForMethod(method, arg));
        let candidates: io::Result<Vec<_>> = candidates.into_iter().collect();
        let candidates = candidates.unwrap();
        let (trials, span) = (1 + random.below(3) as i32, random.below(9) as i32);
        let [one, pool] = [(); 2].map(|()| {
            let mut trial = TrialCompressor::new(candidates.clone()).unwrap();
            trial.setNTrials(trials).setTrialSpan(span);
            trial
        });
        let mut blocks = VecDeque::new();
        for _ in 0..60 {
            let ahead = blocks.len() as i32 + random.below(2) as i32;
            let length = 1 + random.below(60);
            let letters = random.pick(&[1, 4, 200]);
            let data: Vec<u8> = (0..length).map(|_| random.below(letters) as u8).collect();
            let plan = pool.plan(ahead).unwrap();
            let results = plan.codecs.iter().map(|&(method, arg)| {
                let codec = cache.getCompressorForMethod(method, arg).unwrap();
                codec.compress(&data, None).unwrap().into_owned()
            });
            let results: Vec<_> = results.collect();
            seen[usize::from(results.len() > 1)] += 1;
            blocks.push_back((data, plan, results));
            while blocks.len() > random.below(5) {
                let (data, plan, results) = blocks.pop_front().unwrap();
                let bytes = one.compress(&data, None).unwrap().into_owned();
                let settled = pool.settle(&plan, results).unwrap();
                assert!(settled == (one.getMethod().unwrap(), bytes));
            }
        }
    }
    assert!(seen.iter().all(|&n| n >= rounds(100)), "{seen:?}");
}

#[test]
fn sequences_of_the_newest_container_are_not_old() {
    // The size of each sequence is its address as well.
    fn size(containers: &[&[usize]]) -> usize {
        let map = |sizes: &&[usize]| sizes.iter().map(|&size| (size, size)).collect();
        let containers: Vec<BTreeMap<_, _>> = containers.iter().map(map).collect();
        old_sequences(containers.iter())
    }
    let (a, b, c) = (100, 80, 60);
    assert_eq!(size(&[]), 0);
    assert_eq!(size(&[&[a, b]]), 0);
    // Coordinate order: a sequence is old after the last container that needs it.
    assert_eq!(size(&[&[a], &[a], &[a]]), 0);
    assert_eq!(size(&[&[a], &[a], &[b]]), 100);
    assert_eq!(size(&[&[a], &[b], &[b], &[c]]), 180);
    // Name order: every container needs all of them.
    assert_eq!(size(&[&[a, b, c], &[a, b, c], &[a, b, c]]), 0);
    assert_eq!(size(&[&[a, b, c], &[a, c], &[a, c]]), 80);
    // No container needs a sequence any more.
    assert_eq!(size(&[&[a, b], &[]]), 180);
}
