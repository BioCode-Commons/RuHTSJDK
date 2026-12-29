//! Records from readers: EQH-BOXED-RECORDS and EQH-RECORD-HASH.
use super::encoded_records::{bam, decode, fields, Failure};
use super::frames::{cigar_text, header, Frame, Item, Model, REFERENCES};
use crate::htsjdk::samtools::util::BlockGunzipper;
use crate::htsjdk::samtools::{
    BAMFileReader, BAMRecordCodec, DefaultSAMRecordFactory, PrimitiveSamReader, SAMFileHeader,
    SAMRecord, SAMSortOrderChecker, SortOrder, ValidationStringency,
};
use crate::testing::{rounds, Random};
use std::io::Cursor;
use std::sync::Arc;
use ValidationStringency::{LENIENT, SILENT, STRICT};

/// `BAMFileIterator` step by step, on the decompressed records.
struct JavaIterator<'a> {
    codec: BAMRecordCodec<'a>,
    input: Cursor<Vec<u8>>,
    policy: ValidationStringency,
    eager: bool,
    next: Option<SAMRecord>,
    index: i64,
}
impl JavaIterator<'_> {
    fn advance(&mut self) -> Result<(), String> {
        let record = self.codec.decodeFrom(&mut self.input);
        // A record that cannot be read leaves mNextRecord.
        let record = record.map_err(|e| e.tell())?;
        self.next = record.map(|record| record.intoReaderRecord().unwrap());
        let Some(next) = &mut self.next else {
            return Ok(());
        };
        self.index += 1;
        next.setValidationStringency(self.policy);
        if self.policy != SILENT {
            let errors = next.isValidFirstOnly(self.policy == STRICT);
            for mut error in errors.map_err(|e| e.tell())?.into_iter().flatten() {
                error.setRecordNumber(self.index);
                if self.policy == STRICT {
                    let message = format!("SAM validation error: {error}");
                    return Err(format!(
                        "htsjdk.samtools.SAMFormatException: {:?}",
                        Some(message)
                    ));
                }
            }
        }
        if self.eager {
            next.eagerDecode().map_err(|e| e.tell())?;
        }
        Ok(())
    }
    fn next(&mut self) -> Result<Option<SAMRecord>, String> {
        let result = self.next.clone();
        self.advance().map(|()| result)
    }
}

fn show(result: Result<Option<SAMRecord>, impl Failure>) -> String {
    match result {
        Ok(Some(record)) => fields(&record),
        Ok(None) => "null".to_owned(),
        Err(error) => format!("error: {}", error.tell()),
    }
}

/// Some frames of a file. Those of an ordered file come from few places.
fn some_frames(random: &mut Random, damage: usize) -> Vec<Vec<u8>> {
    let ordered = random.one_in(2);
    let mut frames: Vec<Frame> = random.many(12, |random| {
        let style = random.style();
        let mut frame = random.frame(style);
        if ordered {
            (frame.reference, frame.start) = (random.pick(&[0, 1]), random.below(3) as i32);
        }
        frame
    });
    if ordered && !random.one_in(3) {
        frames.sort_by_key(|frame| (frame.reference, frame.start, frame.flags & 16));
    }
    let frames = frames.iter().map(|frame| {
        let mut bytes = frame.bytes();
        if damage > 0 && random.one_in(damage) {
            random.damage(&mut bytes);
        }
        if damage > 0 && random.one_in(10 * damage) {
            // The length of the frame: too small, or longer than the file
            let wrong = random.pick(&[0, 31, -1, bytes.len() as i32 + 10_000]);
            bytes[..4].copy_from_slice(&wrong.to_le_bytes());
        }
        bytes
    });
    frames.collect()
}

/// What `BAMFileIterator` returns and when it fails, also in the calls after an error.
#[test]
fn a_reader_returns_records_and_errors_in_the_order_of_java() {
    let header = header();
    let mut random = Random::new(1);
    let (mut records, mut errors, mut again, mut unsorted) = (0, 0, 0, 0);
    for _ in 0..rounds(150) {
        let damage = random.pick(&[0, 2, 6]);
        let frames = some_frames(&mut random, damage);
        let mut file = bam(&mut random, &header, &frames);
        let policy = random.pick(&[SILENT, SILENT, LENIENT, STRICT]);
        let eager = random.one_in(2);
        let mut java = JavaIterator {
            codec: BAMRecordCodec::new(Arc::clone(&header)),
            input: Cursor::new(frames.concat()),
            policy,
            eager,
            next: None,
            index: 0,
        };
        let what = || format!("{policy:?} {eager} {frames:?}");
        let open = |file: &[u8]| {
            BAMFileReader::fromInputStream(
                Cursor::new(file.to_vec()),
                None,
                eager,
                policy,
                Arc::new(DefaultSAMRecordFactory::new()),
                BlockGunzipper::getDefaultInflaterFactory(),
            )
            .unwrap()
        };
        let mut reader = open(&file);
        let first = java.advance();
        let mut iterator = match reader.getIterator() {
            Ok(iterator) => iterator,
            Err(error) => {
                assert_eq!(first, Err(error.tell()), "{}", what());
                errors += 1;
                continue;
            }
        };
        assert_eq!(first, Ok(()), "{}", what());
        let mut last = None;
        for _ in 0..frames.len() + 3 {
            assert_eq!(
                iterator.hasNext().unwrap(),
                java.next.is_some(),
                "{}",
                what()
            );
            if java.next.is_none() && random.one_in(2) {
                break;
            }
            let expected = show(java.next());
            let found = iterator.nextRecord();
            let found = found.map(|r| r.map(|record| record.intoReaderRecord().unwrap()));
            let found = show(found);
            assert_eq!(found, expected, "{}", what());
            if found.starts_with("error") {
                errors += 1;
            } else {
                records += 1;
                again += usize::from(last.as_ref() == Some(&found));
            }
            last = Some(found);
        }
        if damage > 0 {
            continue;
        }
        // SamReader.AssertingIterator, where the order is that of the coordinates or wrong
        file = bam(&mut random, &header, &frames);
        let mut reader = open(&file);
        let Ok(iterator) = reader.getIterator() else {
            continue;
        };
        let records = iterator.map(|record| {
            let record = record.map_err(|e| e.tell());
            record.map(|record| record.intoReaderRecord().unwrap())
        });
        let mut checker = SAMSortOrderChecker::new(SortOrder::coordinate);
        let mut previous: Option<SAMRecord> = None;
        let expected = records.map(|record| {
            let record = record?;
            let sorted = checker.isSorted(record.clone()).unwrap();
            let before = previous.replace(record.clone());
            if sorted {
                return Ok(Some(record));
            }
            let line = |record: SAMRecord| record.getSAMString().map_err(|e| e.tell());
            let lines = [line(before.unwrap())?, line(record)?];
            let order = "when sorting with coordinate ordering.";
            let message = format!("Record {} should come after {} {order}", lines[0], lines[1]);
            Err(format!(
                "java.lang.IllegalStateException: {:?}",
                Some(message)
            ))
        });
        let expected: Vec<String> = expected.map(show).collect();
        let mut reader = open(&file);
        let mut iterator = PrimitiveSamReader::getIterator(&mut reader).unwrap();
        iterator.assertSorted(SortOrder::coordinate);
        let found: Vec<String> = iterator.map(|r| show(r.map(Some))).collect();
        assert_eq!(found, expected, "{}", what());
        unsorted += found
            .iter()
            .filter(|text| text.contains("should come after"))
            .count();
    }
    let counts = [records, errors, again, unsorted];
    assert!(
        records > 300 && errors > 60 && again > 5 && unsorted > 20,
        "{counts:?}"
    );
}

/// `SAMRecord.hashCode` with the fields of a frame.
fn java_hash(model: &Model) -> i32 {
    let fold = |hash: i32, value: i32| hash.wrapping_mul(31).wrapping_add(value);
    let text = |text: &str| text.encode_utf16().fold(0, |hash, c| fold(hash, c.into()));
    let latin = |bytes: &[u8]| bytes.iter().fold(0, |hash, &b| fold(hash, b.into()));
    let array = |bytes: &[u8]| {
        bytes
            .iter()
            .fold(1, |hash, &b| fold(hash, (b as i8).into()))
    };
    let name = |index: i32| match index {
        -1 => "*",
        index => REFERENCES[index as usize].0,
    };
    // Arrays.hashCode of values with this width
    let values = |size: usize, bytes: &[u8]| {
        bytes.chunks_exact(size).fold(1, |hash, value| {
            let value = match *value {
                [a] => (a as i8).into(),
                [a, b] => i16::from_le_bytes([a, b]).into(),
                [a, b, c, d] => i32::from_le_bytes([a, b, c, d]),
                _ => unreachable!(),
            };
            fold(hash, value)
        })
    };
    // Float.floatToIntBits, which has one value for all NaN
    let float = |bytes: &[u8]| match f32::from_le_bytes(bytes.try_into().unwrap()) {
        value if value.is_nan() => 0x7fc0_0000,
        value => value.to_bits() as i32,
    };
    // The list is a chain of nodes, and only the first has a part in the hash.
    let tags = model.tags.entries().next().map_or(0, |(key, item)| {
        let value = match item {
            Item::Text(bytes) => latin(bytes),
            // A byte with a sign becomes a char.
            Item::Char(c) => (*c as i8 as u16).into(),
            Item::Int(n) if i32::try_from(*n).is_ok() => *n as i32,
            // Long.hashCode
            Item::Int(n) => (n ^ (n >> 32)) as i32,
            Item::Float(bytes) => float(bytes),
            Item::Array(b'c' | b'C', bytes) => values(1, bytes),
            Item::Array(b's' | b'S', bytes) => values(2, bytes),
            Item::Array(b'f', bytes) => {
                let values = bytes.as_chunks::<4>().0.iter().map(|four| float(four));
                values.fold(1, fold)
            }
            Item::Array(_, bytes) => values(4, bytes),
        };
        fold(key.into(), value)
    });
    let parts = [
        array(&model.bases),
        array(&model.quals),
        text(name(model.reference)),
        model.start,
        model.mapq,
        text(&cigar_text(&model.cigar)),
        model.flags,
        text(name(model.mate)),
        model.mate_start,
        model.insert,
        tags,
        model.reference,
        model.mate,
    ];
    parts.into_iter().fold(latin(&model.name), fold)
}

/// The two operations fail like `hashCode`, and nothing else in it can fail.
#[test]
fn a_hash_fails_where_the_fields_are_decoded() {
    let header: Arc<SAMFileHeader> = header();
    let mut random = Random::new(2);
    let (mut fine, mut known, mut failed) = (0, 0, 0);
    for _ in 0..rounds(3000) {
        let style = random.style();
        let frame = random.frame(style);
        let mut bytes = frame.bytes();
        let damaged = random.one_in(2);
        if damaged {
            random.damage(&mut bytes);
        }
        let policy = random.pick(&[SILENT, LENIENT, STRICT]);
        let what = || format!("{policy:?} {frame:?}\n{bytes:?}");
        let mut java = decode(&bytes, &header, policy);
        let record = java.clone().intoReaderRecord().unwrap();
        let twin = record.clone();
        let mut calls = twin.eagerDecode().map_err(|e| e.tell());
        if calls.is_ok() {
            calls = twin
                .tryGetBinaryAttributes()
                .map(|_| ())
                .map_err(|e| e.tell());
        }
        let hash = record.hashCode().map_err(|e| e.tell());
        assert_eq!(hash.as_ref().err(), calls.as_ref().err(), "{}", what());
        // Java's class decodes all fields in one call.
        let decoded = java.eagerDecode().map_err(|e| e.tell());
        assert_eq!(hash.as_ref().err(), decoded.as_ref().err(), "{}", what());
        let Ok(hash) = hash else {
            failed += 1;
            continue;
        };
        fine += 1;
        assert_eq!(
            Ok(hash),
            twin.hashCode().map_err(|e| e.tell()),
            "{}",
            what()
        );
        let decoded = java.intoSAMRecord().unwrap();
        assert_eq!(hash, decoded.hashCode().unwrap(), "{}", what());
        if let (false, Some(model)) = (damaged, Model::new(&frame)) {
            known += 1;
            assert_eq!(hash, java_hash(&model), "{}", what());
        }
    }
    let counts = [fine, known, failed];
    assert!(counts.iter().all(|&n| n > 300), "{counts:?}");
}
