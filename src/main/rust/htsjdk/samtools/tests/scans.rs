//! Scans that leave out what their user does not need, against the ordinary iterator:
//! EQH-READ-END-PROJECTION, EQH-QUALITY-PROJECTION, EQH-INDEX-PROJECTION, EQH-TEXT-FIELDS,
//! EQH-TEXT-LINES and EQH-PACKED-VALIDATION.
use super::encoded_records::{bam, fields};
use super::frames::{header, Frame, Style, REFERENCES};
use crate::htsjdk::samtools::{
    BAMIndexInput, BAMIndexer, CompactReadEnd, DuplicateScoringStrategy, FactorySamReader, Indexer,
    MetricQualityView, QueryInterval, ReadEndInput, ReadQualityInput, SAMFileHeader, SAMLineParser,
    SAMRecord, SAMRecordError, SAMUtils, SamInputResource, SamReader, SamReaderError,
    SamReaderFactory, SamReaderFactoryOption, ScoringStrategy, SortOrder, TextTagCodec,
    ValidationStringency,
};
use crate::system_err::capture::printed;
use crate::testing::{rounds, Random};
use std::{
    fmt::Write,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};
use ValidationStringency::{LENIENT, SILENT, STRICT};

const CIGARS: [&[u32]; 12] = [
    &[0],
    &[0],
    &[0],
    &[4, 0],
    &[0, 4],
    &[0, 1, 0],
    &[0, 2, 0],
    &[4, 0, 2, 0, 1, 0, 4],
    &[0, 3, 0],
    &[5, 0],
    &[0, 1, 2, 0],
    &[7],
];

/// An alignment that the validation accepts, in one of the shapes that the scans know, or in one
/// that differs from them by little.
fn plain_frame(random: &mut Random, number: usize) -> Frame {
    let mut frame = random.frame(Style::Simple);
    // One that every scan takes, unless it has a PG
    let usual = random.one_in(2);
    frame.name = format!("read{number}").into_bytes();
    (frame.reference, frame.start) = (random.pick(&[0, 0, 1]), random.below(200_000) as i32);
    frame.mate_start = random.below(200_000) as i32;
    frame.mate = frame.reference;
    frame.insert = random.below(1000) as i32 - 500;
    frame.mapq = random.pick(&[60, 60, 1, 0]);
    let of_pair = [99, 147, 83, 163, 99, 147, 65, 129, 1024 + 99, 73];
    frame.flags = random.pick(&of_pair);
    if usual {
        (frame.flags, frame.mapq) = (random.pick(&of_pair[..6]), 60);
    } else if random.one_in(2) {
        frame.flags = random.pick(&[0, 16, 1024, 0, 16, 256, 2048, 512]);
        (frame.mate, frame.mate_start, frame.insert) = (-1, -1, 0);
    }
    if frame.quals[0] >= 254 && !random.one_in(4) {
        frame.quals[0] = 30;
    }
    let shape = random.pick(if usual { &CIGARS[..1] } else { &CIGARS });
    let length = frame.length as usize;
    let reads = shape.iter().filter(|op| matches!(op, 0 | 1 | 4 | 7));
    let reads = reads.count();
    if length >= reads {
        let mut left = length;
        let mut parts = reads;
        frame.cigar = Vec::new();
        for &op in shape {
            let count = if matches!(op, 0 | 1 | 4 | 7) {
                parts -= 1;
                let count = if parts == 0 {
                    left
                } else {
                    1 + random.below(left - parts)
                };
                left -= count;
                count
            } else {
                1 + random.below(20)
            };
            frame.cigar.push((count as u32) << 4 | op);
        }
    }
    let mut tags = Vec::new();
    if !random.one_in(12) {
        let group = random.pick(&["a", "group", "group2"]);
        tags.push([b"RGZ", group.as_bytes(), b"\0"].concat());
    }
    if random.one_in(if usual { 6 } else { 3 }) {
        let program = random.pick(&["", "bwa", "bwa", "MarkDuplicates"]);
        tags.push([b"PGZ", program.as_bytes(), b"\0"].concat());
    }
    if frame.flags & 1 == 1 && !random.one_in(5) {
        let mates = ["100M", "7M", "3S97M", "50M2D50M", "*", "0M", "x"];
        let mate = random.pick(if usual { &mates[..2] } else { &mates });
        // In the order of the writers it is the first of these.
        tags.insert(0, [b"MCZ", mate.as_bytes(), b"\0"].concat());
        if random.one_in(2) {
            tags.push(b"MQC\x3c".to_vec());
        }
    }
    tags.push(b"NMC\x02".to_vec());
    if random.one_in(6) {
        // Longer than the tables that the short lists take
        let bytes: Vec<u8> = (0..400).map(|_| random.next() as u8 & 0x3f).collect();
        let count = (bytes.len() as i32).to_le_bytes();
        tags.push([&b"BIBC"[..], &count, &bytes].concat());
        tags.push([&b"XAZ"[..], &[b'x'; 280], b"\0"].concat());
    }
    if random.one_in(4) {
        let at = random.below(tags.len());
        tags.rotate_left(at);
    }
    if random.one_in(40) {
        tags.push(
            random
                .pick(&[
                    &b"RGZgroup\0"[..],
                    b"RGZabsent\0",
                    b"CGBI\0\0\0\0",
                    b"NMc\x05",
                ])
                .to_vec(),
        );
    }
    frame.tags = tags.concat();
    frame
}

/// Most of the frames are plain. A few are anything, and a few bytes can be damaged.
fn frames(random: &mut Random, most: usize, odd: usize) -> Vec<Vec<u8>> {
    let count = random.below(most);
    let mut all: Vec<_> = (0..count)
        .map(|i| {
            let mut bytes = if random.one_in(odd) {
                random.frame(Style::Any).bytes()
            } else {
                plain_frame(random, i).bytes()
            };
            if random.one_in(2 * odd) {
                random.damage(&mut bytes);
            }
            bytes
        })
        .collect();
    if random.one_in(2) {
        all.sort_by_key(|bytes| {
            let int = |at: usize| i32::from_le_bytes(*bytes[at..].first_chunk().unwrap());
            (int(4) as u32, int(8))
        });
    }
    all
}

fn sorted_header() -> SAMFileHeader {
    let mut header = Arc::into_inner(header()).unwrap();
    header.setSortOrder(SortOrder::coordinate);
    header
}

struct Directory(PathBuf);
impl Directory {
    fn new(name: &str) -> Self {
        let name = format!("scans-{name}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    /// A file with the frames, now and then a truncated one
    fn write(&self, random: &mut Random, frames: &[Vec<u8>]) -> PathBuf {
        let mut file = bam(random, &header(), frames);
        if random.one_in(12) {
            file.truncate(file.len() - random.below(file.len() / 3));
        }
        let path = self.0.join("in.bam");
        fs::write(&path, file).unwrap();
        path
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Reader = FactorySamReader<'static>;

/// The same file in two readers, or None if its header is damaged.
fn two_readers(
    path: &Path,
    policy: ValidationStringency,
    options: &[SamReaderFactoryOption],
) -> Option<[Reader; 2]> {
    let mut factory = SamReaderFactory::make();
    factory.setValidationStringency(policy);
    factory.enable(options.iter().copied());
    let open = || factory.openResource(SamInputResource::ofFile(path)).ok();
    Some([open()?, open()?])
}

/// Rows and records that were compared, and errors that both gave
#[derive(Debug, Default)]
struct Seen {
    rows: usize,
    failures: usize,
}

/// Both give the same number of items and the same messages and errors at each call, also behind
/// an error.
fn compare<A, B>(
    seen: &mut Seen,
    fast: Result<impl Iterator<Item = Result<A, SamReaderError>>, SamReaderError>,
    full: Result<impl Iterator<Item = Result<B, SamReaderError>>, SamReaderError>,
    mut same: impl FnMut(usize, A, B),
) {
    let (mut fast, mut full) = match (fast, full) {
        (Ok(fast), Ok(full)) => (fast, full),
        (fast, full) => {
            let errors = [fast.err(), full.err()].map(|e| e.map(|e| e.to_string()));
            assert_eq!(errors[0], errors[1]);
            seen.failures += 1;
            return;
        }
    };
    let mut failures = 0;
    for i in 0.. {
        let (row, messages) = printed(|| fast.next());
        let (record, expected) = printed(|| full.next());
        assert_eq!(messages, expected, "{i}");
        match (row, record) {
            (None, None) => return,
            (Some(Ok(row)), Some(Ok(record))) => {
                seen.rows += 1;
                same(i, row, record);
            }
            (row, record) => {
                let errors = [row.map(|r| r.err()), record.map(|r| r.err())];
                let [row, record] = errors.map(|e| e.map(|e| e.map(|e| e.to_string())));
                assert_eq!(row, record, "{i}");
                seen.failures += 1;
                failures += 1;
                if failures == 3 {
                    return;
                }
            }
        }
    }
}

fn assert_end(
    end: &CompactReadEnd,
    fragment: bool,
    program: Option<&str>,
    record: &SAMRecord,
    strategy: ScoringStrategy,
) {
    let reverse = record.getReadNegativeStrandFlag();
    let five = if reverse {
        record.getUnclippedEnd()
    } else {
        record.getUnclippedStart()
    };
    let score = DuplicateScoringStrategy::computeDuplicateScore(record, strategy);
    assert_eq!(
        (end.reference, end.alignment_start, end.coordinate),
        (
            record.getReferenceIndex().unwrap(),
            record.getAlignmentStart(),
            five.unwrap()
        )
    );
    assert_eq!((end.reverse, end.score), (reverse, score.unwrap()));
    assert_eq!(fragment, !record.getReadPairedFlag());
    if fragment {
        assert!(!end.first);
    } else {
        assert_eq!(end.first, record.getFirstOfPairFlag().unwrap());
        assert!(!record.getMateUnmappedFlag().unwrap());
        assert_eq!(record.getMateReferenceIndex().unwrap(), end.reference);
    }
    let group = record.getReadGroup().unwrap().unwrap();
    let (key_group, name) = end.key.split_at(end.group_len);
    assert_eq!(key_group, group.getReadGroupId().unwrap());
    assert_eq!(Some(name), record.tryGetReadName().unwrap());
    let expected = record.getStringAttribute("PG").unwrap();
    assert_eq!((end.program.as_deref(), program), (expected, expected));
    assert!(!record.getReadUnmappedFlag() && !record.isSecondaryOrSupplementary());
    assert!(!record.getReadFailsVendorQualityCheckFlag());
}

#[test]
fn read_ends_of_fragments_and_gaps_are_those_of_the_record() {
    let mut random = Random::new(71);
    let directory = Directory::new("ends");
    let mut seen = Seen::default();
    let (mut pairs, mut fragments, mut programs, mut gaps) = ([0; 3], [0; 3], 0, 0);
    for round in 0..rounds(400) {
        let frames = frames(&mut random, 40, 12);
        let path = directory.write(&mut random, &frames);
        let policy = [SILENT, SILENT, SILENT, LENIENT, STRICT][round % 5];
        let options = [SamReaderFactoryOption::EAGERLY_DECODE];
        let options = if round % 11 == 0 { &[] } else { &options[..] };
        let Some([mut fast, mut full]) = two_readers(&path, policy, options) else {
            continue;
        };
        fast.prepare_packed_bam_scan(0);
        let mode = random.below(3);
        let strategy = if mode == 1 {
            ScoringStrategy::TOTAL_MAPPED_REFERENCE_LENGTH
        } else {
            ScoringStrategy::SUM_OF_BASE_QUALITIES
        };
        let (rows, messages) = printed(|| fast.iterator());
        let (full, expected) = printed(|| full.iterator());
        assert_eq!(messages, expected);
        let mut check =
            |row, fragment: bool, program: Option<Box<str>>, record: SAMRecord| match row {
                ReadEndInput::Full(row) => {
                    assert!(program.is_none() && !fragment);
                    assert_eq!(
                        printed(|| fields(&row)),
                        printed(|| fields(&record)),
                        "{round}"
                    );
                }
                ReadEndInput::Compact(end) => {
                    assert_end(&end, fragment, program.as_deref(), &record, strategy);
                    let count = if fragment { &mut fragments } else { &mut pairs };
                    count[mode] += 1;
                    programs += usize::from(program.is_some());
                    gaps += usize::from(record.getCigarLength().unwrap() > 1);
                }
            };
        match mode {
            0 => compare(
                &mut seen,
                rows.map(|r| r.into_read_ends(true).with_fragments().with_program_ids()),
                full,
                |_, (row, fragment, program), record| check(row, fragment, program, record),
            ),
            1 => compare(
                &mut seen,
                rows.map(|r| r.into_mapped_length_ends()),
                full,
                |_, (row, fragment, program), record| check(row, fragment, program, record),
            ),
            _ if round % 2 == 0 => compare(
                &mut seen,
                rows.map(|r| r.into_read_ends(true).with_fragments()),
                full,
                // Without program_ids a row with a PG is full.
                |_, (row, fragment), record| check(row, fragment, None, record),
            ),
            _ => compare(
                &mut seen,
                rows.map(|r| r.into_read_ends(true).with_cigar_projection()),
                full,
                |_, row, record| check(row, false, None, record),
            ),
        }
    }
    assert!(seen.rows > 5000 && seen.failures > 50, "{seen:?}");
    let enough = pairs.iter().chain(&fragments).all(|&n| n > 10);
    assert!(enough, "{pairs:?} {fragments:?}");
    assert!(programs > 100 && gaps > 100, "{programs} {gaps}");
}

fn assert_qualities(row: &ReadQualityInput, record: &SAMRecord) {
    let name = row.tryGetReadName().map_err(|e| e.to_string());
    assert_eq!(name, record.tryGetReadName().map_err(|e| e.to_string()));
    let qualities = row.tryGetBaseQualities().map_err(|e| e.to_string());
    let expected = record.tryGetBaseQualities().map_err(|e| e.to_string());
    assert_eq!(qualities, expected);
    assert_eq!(row.getReadName(), name.unwrap_or(None));
    assert_eq!(row.getBaseQualities(), qualities.unwrap_or(None));
    let other = record.isSecondaryOrSupplementary();
    assert_eq!(row.isSecondaryOrSupplementary(), other);
}

#[test]
fn qualities_without_a_record_are_those_of_the_record() {
    let mut random = Random::new(72);
    let directory = Directory::new("qualities");
    let mut seen = Seen::default();
    // Rows of each kind of scan without a record
    let mut short = [0; 3];
    for round in 0..rounds(400) {
        let frames = frames(&mut random, 40, 16);
        let path = directory.write(&mut random, &frames);
        let mode = random.below(3);
        let usual = if mode == 0 { STRICT } else { SILENT };
        let policy = random.pick(&[usual, usual, usual, STRICT, LENIENT, SILENT]);
        let Some([mut fast, mut full]) = two_readers(&path, policy, &[]) else {
            continue;
        };
        fast.prepare_packed_bam_scan(0);
        let (rows, messages) = printed(|| fast.iterator());
        let (full, expected) = printed(|| full.iterator());
        assert_eq!(messages, expected);
        let rows = rows.map(|rows| match mode {
            0 => rows.into_read_qualities(),
            1 => rows.into_metric_qualities(),
            _ => rows.into_alignment_metrics(),
        });
        compare(&mut seen, rows, full, |i, row, record| {
            assert_qualities(&row, &record);
            let mate = row.metric_alignment();
            match row.metric_quality_view() {
                Some(MetricQualityView::Full(row)) => {
                    assert!(mate.is_none());
                    let [row, record] = [row, &record].map(|r| printed(|| fields(r)));
                    assert_eq!(row, record, "{round} {i}");
                }
                None => {
                    assert_eq!((mode, policy), (0, STRICT));
                    assert!(mate.is_none());
                    short[0] += 1;
                }
                Some(MetricQualityView::Packed {
                    flags,
                    bases,
                    qualities,
                }) => {
                    assert_eq!(policy, SILENT);
                    short[mode] += 1;
                    assert_eq!(i32::from(flags), record.getFlags());
                    let length = qualities.len();
                    assert_eq!(length as i32, record.getReadLength());
                    let bases = SAMUtils::compressedBasesToBytes(length as i32, bases, 0).unwrap();
                    assert_eq!(Some(&bases[..]), record.tryGetReadBases().unwrap());
                    assert_eq!(mate.is_some(), mode == 2);
                    let Some(mate) = mate else { return };
                    assert_eq!(
                        (mate.start, mate.mate_start, mate.insert_size),
                        (
                            record.getAlignmentStart(),
                            record.getMateAlignmentStart(),
                            record.getInferredInsertSize()
                        )
                    );
                    let cigar = SAMUtils::getMateCigar(&record).unwrap().unwrap();
                    assert_eq!(mate.mate_length, cigar.getReferenceLength());
                    assert_eq!(cigar.getReadLength(), cigar.getReferenceLength());
                    assert_eq!(mate.mapping_quality, record.getMappingQuality());
                    let quality = record.getIntegerAttribute("MQ").unwrap();
                    assert_eq!(mate.mate_quality, quality);
                    assert_eq!(record.getCigarLength().unwrap(), 1);
                }
            }
        });
    }
    assert!(seen.rows > 4000 && seen.failures > 50, "{seen:?}");
    assert!(short.iter().all(|&n| n > 100), "{short:?}");
}

#[test]
fn an_index_without_records_is_that_of_the_records() {
    let mut random = Random::new(73);
    let directory = Directory::new("index");
    let mut seen = Seen::default();
    let (mut whole, mut short, mut refused) = (0, 0, 0);
    let coordinate = sorted_header();
    for round in 0..rounds(400) {
        let odd = random.pick(&[20, 1000]);
        let frames = frames(&mut random, 60, odd);
        let path = directory.write(&mut random, &frames);
        let policy = [SILENT, STRICT, LENIENT][round % 3];
        let source = [SamReaderFactoryOption::INCLUDE_SOURCE_IN_RECORDS];
        let options = if round % 13 == 0 { &[] } else { &source[..] };
        let Some([mut fast, mut full]) = two_readers(&path, policy, options) else {
            continue;
        };
        let mut files = [Vec::new(), Vec::new()];
        let [file, expected] = &mut files;
        let mut index = BAMIndexer::new(file, &coordinate).unwrap();
        let mut ordinary = BAMIndexer::new(expected, &coordinate).unwrap();
        let mut failed = false;
        let (rows, messages) = printed(|| fast.index_records());
        let (records, expected) = printed(|| full.iterator());
        assert_eq!(messages, expected);
        compare(&mut seen, rows, records, |i, row, record| {
            let other = BAMIndexInput::full(record.clone());
            assert_eq!(row.offsets(), other.offsets(), "{round} {i}");
            assert_eq!(row.reference(), other.reference());
            short += usize::from(row.is_mapped());
            if failed {
                return;
            }
            let (result, messages) = printed(|| index.processInput(&row));
            let (expected, others) = printed(|| ordinary.processAlignment(&record));
            assert_eq!(messages, others);
            let results = [result, expected].map(|r| r.map_err(|e| e.to_string()));
            assert_eq!(results[0], results[1], "{round} {i}");
            failed = results[0].is_err();
        });
        refused += usize::from(failed);
        if !failed {
            index.finish().unwrap();
            ordinary.finish().unwrap();
            drop((index, ordinary));
            assert!(files[0] == files[1], "{round}");
            whole += 1;
        }
    }
    assert!(seen.rows > 5000 && seen.failures > 30, "{seen:?}");
    let counts = [whole, short, refused];
    assert!(whole > 50 && short > 1000 && refused > 50, "{counts:?}");
}

/// The indexer of a stream takes such rows, too. Its error is that of the first record that fails.
#[test]
fn the_index_of_a_stream_is_that_of_its_records() {
    let mut random = Random::new(79);
    let directory = Directory::new("stream");
    let (file, expected) = (directory.0.join("a.bai"), directory.0.join("b.bai"));
    let (mut whole, mut failed) = (0, 0);
    for _ in 0..rounds(300) {
        let odd = random.pick(&[20, 1000]);
        let mut frames = frames(&mut random, 60, odd);
        if !random.one_in(4) {
            let field = |frame: &[u8], at: usize| {
                let bytes = frame.get(at..at + 4)?.try_into().ok()?;
                Some(i32::from_le_bytes(bytes))
            };
            frames.sort_by_key(|frame| (field(frame, 4), field(frame, 8)));
        }
        let bytes = bam(&mut random, &Arc::new(sorted_header()), &frames);
        let (result, messages) = printed(|| Indexer::new(&file, Cursor::new(&bytes)).run());
        let (records, others) = printed(|| -> Result<(), String> {
            let mut factory = SamReaderFactory::make();
            factory.setValidationStringency(SILENT);
            factory.enable([SamReaderFactoryOption::INCLUDE_SOURCE_IN_RECORDS]);
            let input = SamInputResource::ofInputStream(Cursor::new(&bytes));
            let mut reader = factory.openResource(input).map_err(|e| e.to_string())?;
            let mut index = BAMIndexer::fromFile(&expected, &sorted_header()).unwrap();
            for record in reader.iterator().map_err(|e| e.to_string())? {
                let record = record.map_err(|e| e.to_string())?;
                index.processAlignment(&record).map_err(|e| e.to_string())?;
            }
            index.finish().map_err(|e| e.to_string())
        });
        assert_eq!(messages, others);
        assert_eq!(result.map_err(|e| e.to_string()), records);
        assert!(fs::read(&file).unwrap() == fs::read(&expected).unwrap());
        *(if records.is_ok() {
            &mut whole
        } else {
            &mut failed
        }) += 1;
    }
    assert!(whole > 60 && failed > 60, "{whole} {failed}");
}

/// A record with a reference and no position is not compared with the current reference of the
/// index. The one after it is, and HTSJDK names it in the error.
#[test]
fn an_index_of_unsorted_records_fails_behind_one_without_a_position() {
    let mut random = Random::new(77);
    let directory = Directory::new("unsorted");
    let mut frames: Vec<_> = (0..4).map(|i| plain_frame(&mut random, i)).collect();
    for (frame, (reference, start)) in frames.iter_mut().zip([(1, 5), (0, -1), (0, 7), (0, 9)]) {
        (frame.reference, frame.start, frame.flags) = (reference, start, 0);
        (frame.mate, frame.mate_start, frame.insert) = (-1, -1, 0);
        frame.cigar = vec![(frame.length as u32) << 4];
        frame.tags = b"NMC\x02".to_vec();
    }
    frames[1].flags = 4;
    let bytes: Vec<_> = frames.iter().map(Frame::bytes).collect();
    let path = directory.0.join("in.bam");
    let header_of_index = sorted_header();
    let mut mapped = 0;
    // The members of each file end at other places.
    for _ in 0..20 {
        fs::write(&path, bam(&mut random, &header(), &bytes)).unwrap();
        let options = [SamReaderFactoryOption::INCLUDE_SOURCE_IN_RECORDS];
        let [mut fast, mut full] = two_readers(&path, SILENT, &options).unwrap();
        let mut index = BAMIndexer::new(Vec::new(), &header_of_index).unwrap();
        let mut ordinary = BAMIndexer::new(Vec::new(), &header_of_index).unwrap();
        let rows: Vec<_> = fast.index_records().unwrap().map(Result::unwrap).collect();
        assert!(!rows[2].is_mapped());
        mapped += usize::from(rows[3].is_mapped());
        for (i, record) in full.iterator().unwrap().enumerate() {
            let results = [
                index.processInput(&rows[i]),
                ordinary.processAlignment(&record.unwrap()),
            ];
            let [result, expected] = results.map(|r| r.map_err(|e| e.to_string()));
            assert_eq!(result.is_err(), i >= 2);
            if i < 3 {
                assert_eq!(result, expected);
            }
        }
    }
    assert!(mapped > 5, "{mapped}");
}

/// Change the spelling of one field, mostly to one that Java still reads.
fn respell(random: &mut Random, line: &str) -> String {
    let mut fields: Vec<String> = line.split('\t').map(str::to_owned).collect();
    let at = random.below(fields.len() + 2);
    let Some(field) = fields.get_mut(at) else {
        let tag = random.pick(&[
            "NM:i:3",
            "XX:i:+7",
            "XX:i:007",
            "XX:i:-0",
            "XX:f:1.0",
            "XX:f:1e3",
            "XX:A:c",
            "XX:Z:",
            "XX:Z: ",
            "XX:H:0aFF",
            "XX:B:c,1,-2",
            "XX:B:C,255",
            "XX:B:f,1.5,2",
            "XX:B:c",
            "X:i:1",
            "XX:q:1",
            "RG:Z:a",
            "RG:Z:absent",
            "XX:i:4294967295",
            "XX:i:99999999999",
            "AA:i:1",
            "xx:i:1",
            "0X:i:1",
            "CG:Z:x",
            "XX:Z:a:b",
        ]);
        fields.push(tag.to_owned());
        return fields.join("\t");
    };
    *field = match at {
        1 | 3 | 4 | 7 | 8 if random.one_in(2) => {
            let text = field.trim_start_matches('-').to_owned();
            random
                .pick(&["+@", "0@", "-@", "@ ", "@0", "", "x"])
                .replace('@', &text)
        }
        2 | 6 => random
            .pick(&["=", "*", "one", "two", "absent", ""])
            .to_owned(),
        5 => random
            .pick(&["*", "10M", "010M", "5M5M", "0M", "10m", "4H10M", "10", ""])
            .to_owned(),
        9 => match random.below(4) {
            0 => field.to_ascii_lowercase(),
            1 => field.replacen('A', ".", 1),
            2 => field.replacen('C', "=", 1),
            _ => "*".to_owned(),
        },
        10 => match random.below(4) {
            0 => "*".to_owned(),
            1 => format!("{field}I"),
            2 => field.replacen(|_| true, " ", 1),
            _ => field.replacen(|_| true, "~", 1),
        },
        _ => {
            let mut text = field.clone();
            let place = random.below(text.len() + 1);
            text.insert(place, random.pick(b" @~.:\x7fa") as char);
            text
        }
    };
    if random.one_in(20) {
        fields.truncate(at);
    }
    fields.join("\t")
}

#[test]
fn lines_without_records_are_those_of_the_records() {
    let mut random = Random::new(74);
    let head = {
        let mut text = String::from("@HD\tVN:1.6\n");
        for (name, length) in REFERENCES {
            writeln!(text, "@SQ\tSN:{name}\tLN:{length}").unwrap();
        }
        text + "@RG\tID:a\tSM:s\n@RG\tID:group\tSM:s\n@RG\tID:group2\tSM:s\n"
    };
    let mut seen = Seen::default();
    let (mut kept, mut changed) = (0, 0);
    for round in 0..rounds(600) {
        let mut text = head.clone();
        for i in 0..random.below(30) {
            let frame = plain_frame(&mut random, i);
            let record = super::encoded_records::decode(&frame.bytes(), &header(), SILENT);
            let Ok(record) = record.intoReaderRecord() else {
                continue;
            };
            let Ok(mut line) = record.getSAMString() else {
                continue;
            };
            if random.one_in(4) {
                line = respell(&mut random, &line);
            }
            text += &line;
            text += "\n";
        }
        let mut factory = SamReaderFactory::make();
        factory.setValidationStringency([STRICT, LENIENT, SILENT][round % 3]);
        let open = || {
            let input = SamInputResource::ofInputStream(Cursor::new(text.clone().into_bytes()));
            factory.openResource(input)
        };
        let (mut fast, mut full) = match (open(), open()) {
            (Ok(fast), Ok(full)) => (fast, full),
            (fast, full) => {
                // The first line looks like one of the header.
                let errors = [fast.err(), full.err()].map(|e| e.unwrap().to_string());
                assert_eq!(errors[0], errors[1]);
                continue;
            }
        };
        let (lines, messages) = printed(|| fast.try_text_sam_lines());
        let (records, expected) = printed(|| full.iterator());
        assert_eq!(messages, expected);
        let lines = lines.map(|lines| lines.expect("a text"));
        let records = records.map(|records| records.map(|record| Ok(record?.getSAMString()?)));
        compare(
            &mut seen,
            lines,
            records,
            |i, line: String, expected: String| {
                assert_eq!(line, expected, "{round} {i}");
                let same = text.contains(&format!("\n{expected}\n"));
                kept += usize::from(same);
                changed += usize::from(!same);
            },
        );
    }
    assert!(seen.rows > 4000 && seen.failures > 100, "{seen:?}");
    assert!(kept > 3000 && changed > 100, "{kept} {changed}");
}

#[test]
fn a_line_gives_the_record_of_its_fields() {
    let mut random = Random::new(76);
    let header = header();
    let codec = TextTagCodec::new();
    let [parser, own] = [SAMRecord::for_text_line, SAMRecord::new].map(|record| {
        SAMLineParser::withFactory(Some(Arc::new(record)), SILENT, header.clone(), None, None)
            .unwrap()
    });
    let (mut read, mut failed, mut tagged) = (0, 0, 0);
    for round in 0..rounds(6000) {
        let frame = plain_frame(&mut random, round);
        let record = super::encoded_records::decode(&frame.bytes(), &header, SILENT);
        let Ok(mut line) = record.intoReaderRecord().unwrap().getSAMString() else {
            continue;
        };
        for _ in 0..random.below(4) {
            line = respell(&mut random, &line);
        }
        let parse = |parser: &SAMLineParser, line: &str| {
            let (record, messages) = printed(|| parser.parseLine(line));
            let record = record.map(|r| fields(&r)).map_err(|e| e.to_string());
            (record, messages)
        };
        let (record, messages) = parse(&parser, &line);
        assert_eq!(parse(&own, &line), (record.clone(), messages.clone()));
        // The codec and the setter for each tag, as in Java
        let parts: Vec<_> = line.split('\t').collect();
        let Some((first, tags)) = parts.split_first_chunk::<11>() else {
            assert!(record.is_err());
            failed += 1;
            continue;
        };
        if parts.contains(&"") {
            failed += usize::from(record.is_err());
            continue;
        }
        // One tab more is allowed, but not for the short way.
        let longer = parse(&parser, &format!("{line}\t"));
        let model = parser.parseLine(&first.join("\t"));
        let model = model.map_err(|e| e.to_string()).and_then(|mut record| {
            for tag in tags {
                // SILENT leaves out a tag that the codec refuses. A name of another length than
                // 2 passes the codec, but not the setter.
                if let Ok(entry) = codec.decode(tag) {
                    record.setDecodedTag(entry).map_err(|e| e.to_string())?;
                }
            }
            Ok(fields(&record))
        });
        match (record, model) {
            (Ok(record), Ok(model)) => {
                assert_eq!(record, model, "{line}");
                assert_eq!(longer.0.as_ref(), Ok(&record), "{line}");
                read += 1;
                tagged += usize::from(tags.len() > 2);
            }
            (record, model) => {
                assert!(
                    record.is_err() && model.is_err() && longer.0.is_err(),
                    "{line}"
                );
                failed += 1;
            }
        }
    }
    assert!(
        read > 2000 && failed > 200 && tagged > 1000,
        "{read} {failed} {tagged}"
    );
}

#[test]
fn lines_are_only_made_of_a_text_with_ordinary_records() {
    let text = b"@HD\tVN:1.6\n@SQ\tSN:c\tLN:9\nr\t4\t*\t0\t0\t*\t*\t0\t0\tA\tI\n";
    let open = |own: bool, source: bool| {
        let mut factory = SamReaderFactory::make();
        if own {
            let records = crate::htsjdk::samtools::DefaultSAMRecordFactory::new();
            factory.samRecordFactory(Arc::new(records));
        }
        factory.setOption(SamReaderFactoryOption::INCLUDE_SOURCE_IN_RECORDS, source);
        let input = SamInputResource::ofInputStream(Cursor::new(text.to_vec()));
        factory.openResource(input).unwrap()
    };
    for (own, source) in [(false, false), (true, false), (false, true)] {
        let mut reader = open(own, source);
        let lines = reader.try_text_sam_lines().unwrap();
        assert_eq!(lines.is_some(), !own && !source);
        if let Some(lines) = lines {
            assert_eq!(lines.map(Result::unwrap).count(), 1);
        } else {
            // Nothing was read.
            drop(lines);
            assert_eq!(reader.iterator().unwrap().count(), 1);
        }
    }
    let path = Directory::new("lines");
    let mut random = Random::new(1);
    let frame = plain_frame(&mut random, 0).bytes();
    let file = path.0.join("a.bam");
    fs::write(&file, bam(&mut random, &header(), &[frame])).unwrap();
    let mut reader = SamReaderFactory::make().open(&file).unwrap();
    assert!(reader.try_text_sam_lines().unwrap().is_none());
    assert_eq!(reader.iterator().unwrap().count(), 1);
}

/// The kinds of passes that leave valid fields encoded
#[test]
fn records_of_a_private_pass_are_validated_like_any_other() {
    let mut random = Random::new(75);
    let directory = Directory::new("passes");
    let mut seen = [(); 4].map(|_| Seen::default());
    let mut kept = [0; 4];
    for round in 0..rounds(800) {
        let odd = random.pick(&[10, 60]);
        let mut frames = frames(&mut random, 40, odd);
        let pass = round % 4;
        if pass == 3 {
            // A query needs an index, and an index the order.
            frames = (0..random.below(40))
                .map(|i| plain_frame(&mut random, i).bytes())
                .collect();
            frames.sort_by_key(|f| (f[4], i32::from_le_bytes(*f[8..].first_chunk().unwrap())));
        }
        let path = directory.write(&mut random, &frames);
        let index = path.with_extension("bam.bai");
        let _ = fs::remove_file(&index);
        if pass == 3 {
            let mut factory = SamReaderFactory::make();
            factory.setValidationStringency(SILENT);
            factory.enable([SamReaderFactoryOption::INCLUDE_SOURCE_IN_RECORDS]);
            let Ok(mut reader) = factory.open(&path) else {
                continue;
            };
            let coordinate = sorted_header();
            let Ok(records) = reader.iterator() else {
                continue;
            };
            // A sentinel with an empty CG fails once, leaving the sentinel cached.
            // Index its span, but let both queries see the original bad tag.
            let records = records.map_while(Result::ok).inspect(|record| {
                if let Err(error) = record.getCigarOrNull() {
                    assert!(
                        matches!(&error, SAMRecordError::IllegalState(message)
                        if message.contains("Found 0 operators.")),
                        "{round}: {error}"
                    );
                }
            });
            BAMIndexer::createIndex(records, &coordinate, &index).unwrap();
            if random.one_in(2) {
                // Now damage a record that the index already has.
                let at = random.below(frames.len().max(1));
                if let Some(frame) = frames.get_mut(at) {
                    let flags = frame[18];
                    frame[18] = flags ^ random.pick(&[2, 8, 64]);
                    let mut again = Random::new(9);
                    fs::write(&path, bam(&mut again, &header(), &frames)).unwrap();
                }
            }
        }
        let policy = random.pick(&[STRICT, STRICT, STRICT, LENIENT, SILENT]);
        let mut factory = SamReaderFactory::make();
        factory.setValidationStringency(policy);
        let open = || {
            let mut input = SamInputResource::ofFile(&path);
            if index.exists() {
                input.indexFile(&index);
            }
            factory.openResource(input).ok()
        };
        let (Some(mut fast), Some(mut full)) = (open(), open()) else {
            continue;
        };
        let intervals = [
            QueryInterval::new(0, 1, 90_000).unwrap(),
            QueryInterval::new(1, 40_000, -1).unwrap(),
        ];
        let (records, messages) = printed(|| match pass {
            0 => fast.final_bam_tag_iterator(),
            1 => fast.coordinate_sort_iterator(),
            2 => {
                fast.prepare_packed_bam_scan(0);
                fast.iterator()
            }
            _ => {
                fast.prepare_packed_bam_queries();
                fast.query(&intervals, false)
            }
        });
        let (expected, others) = printed(|| match pass {
            3 => full.query(&intervals, false),
            _ => full.iterator(),
        });
        assert_eq!(messages, others, "{round}");
        compare(&mut seen[pass], records, expected, |i, record, expected| {
            kept[pass] += usize::from(record.getVariableBinaryRepresentation().is_some());
            let [line, others] = [&record, &expected].map(|r| printed(|| fields(r)));
            assert_eq!(line, others, "{round} {i}");
        });
    }
    let enough = seen.iter().all(|s| s.rows > 1000 && s.failures > 50);
    assert!(enough, "{seen:?}");
    assert!(kept.iter().all(|&n| n > 500), "{kept:?}");
}

#[test]
fn a_reader_of_another_format_gives_ordinary_records_to_each_scan() {
    let text = "@HD\tVN:1.6\n@SQ\tSN:c\tLN:99\n@RG\tID:a\tSM:s\n\
                r\t99\tc\t5\t60\t2M\t=\t9\t6\tAC\tII\tPG:Z:p\tRG:Z:a\n";
    let open = || {
        let input = SamInputResource::ofInputStream(Cursor::new(text.as_bytes().to_vec()));
        let mut reader = SamReaderFactory::make().openResource(input).unwrap();
        // These are hints for BAM files.
        reader.prepare_sequential_bam_scan(4);
        reader.prepare_bam_inflate_ahead(4);
        reader.prepare_bam_text_scan(4);
        reader.prepare_packed_bam_queries();
        reader
    };
    let line = text.lines().last().unwrap();
    for scan in 0..5 {
        let mut reader = open();
        let record = match scan {
            0 => reader.final_bam_tag_iterator().unwrap().next().unwrap(),
            1 => reader.coordinate_sort_iterator().unwrap().next().unwrap(),
            2 => {
                let mut rows = reader.iterator().unwrap().into_mapped_length_ends();
                assert!(rows.hasNext());
                match rows.next().unwrap().unwrap() {
                    (ReadEndInput::Full(record), false, None) => Ok(*record),
                    _ => panic!("a short row of a text"),
                }
            }
            3 => {
                let mut rows = reader.iterator().unwrap().into_metric_qualities();
                let row = rows.next().unwrap().unwrap();
                match row.metric_quality_view() {
                    Some(MetricQualityView::Full(record)) => Ok(record.clone()),
                    _ => panic!("a short row of a text"),
                }
            }
            _ => {
                let row = reader.index_records().unwrap().next().unwrap().unwrap();
                assert!(row.offsets().is_none() && !row.is_mapped());
                continue;
            }
        };
        assert_eq!(record.unwrap().getSAMString().unwrap(), line);
    }
}
