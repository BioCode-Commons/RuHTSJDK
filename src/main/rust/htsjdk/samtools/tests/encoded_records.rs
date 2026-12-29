//! The encoded form of a record: EQH-RECORD-OUTPUT, EQH-TAG-EDITS, EQH-MATE-TAGS,
//! EQH-DEFERRED-FIELDS, EQH-READ-END-PROJECTION, EQH-PACKED-TAGS, EQH-EAGER-SCALARS and
//! EQH-COUNT-BASES.
use super::frames::{cigar_text, header, number, Frame, Item, List, Model, Style, CG, REFERENCES};
use crate::htsjdk::samtools::binary_tag_codec::ScalarTags;
use crate::htsjdk::samtools::util::BlockCompressedOutputStream;
use crate::htsjdk::samtools::{
    BAMFileReaderError, BAMProgramEditor, BAMRecord, BAMRecordCodec, BAMRecordError,
    BinaryTagCodec, DuplicateScoringStrategy, PackedRecords, ReadEndInput, RecordUnpacker,
    SAMAttributeError, SAMFileHeader, SAMRecord, SAMRecordError, SAMTag, SAMTagValue,
    SAMValidationError, SamInputResource, SamPairUtil, SamReader, SamReaderError, SamReaderFactory,
    SamReaderFactoryOption, ScoringStrategy, ValidationStringency,
};
use crate::system_err::capture::printed;
use crate::testing::{rounds, Random};
use std::convert::Infallible;
use std::fmt::Debug;
use std::io::Cursor;
use std::sync::Arc;
use ValidationStringency::{LENIENT, SILENT, STRICT};

pub(super) fn decode(
    bytes: &[u8],
    header: &Arc<SAMFileHeader>,
    policy: ValidationStringency,
) -> BAMRecord {
    let codec = BAMRecordCodec::new(header.clone());
    let record = codec.decodeFrom(bytes).expect("the frame is complete");
    let mut record = record.expect("a frame");
    record.setValidationStringency(policy);
    record
}

/// The class and the message of an exception.
pub(super) trait Failure {
    fn tell(&self) -> String;
}
impl Failure for BAMRecordError {
    fn tell(&self) -> String {
        format!("{}: {:?}", self.className(), self.getMessage())
    }
}
impl Failure for SAMRecordError {
    fn tell(&self) -> String {
        format!("{}: {:?}", self.className(), self.getMessageOrNull())
    }
}
impl Failure for SAMAttributeError {
    fn tell(&self) -> String {
        format!("{}: {:?}", self.className(), self.getMessageOrNull())
    }
}
impl Failure for BAMFileReaderError {
    fn tell(&self) -> String {
        format!("{}: {:?}", self.className(), self.getMessage())
    }
}
impl Failure for SamReaderError {
    fn tell(&self) -> String {
        format!("{}: {:?}", self.className(), self.getMessage())
    }
}
/// An error that has been told already.
impl Failure for String {
    fn tell(&self) -> String {
        self.clone()
    }
}
impl Failure for Infallible {
    fn tell(&self) -> String {
        match *self {}
    }
}

fn text<T: Debug>(result: Result<T, impl Failure>) -> String {
    match result {
        Ok(value) => format!("{value:?}"),
        Err(e) => e.tell(),
    }
}

/// The record with all fields decoded, which has no encoded form any more.
fn plain(record: &BAMRecord) -> Result<SAMRecord, String> {
    let mut record = record.clone();
    record.eagerDecode().map_err(|e| e.tell())?;
    record.intoSAMRecord().map_err(|e| e.tell())
}

/// What the encoder writes to a stream and to a writer of records.
fn outputs(record: &SAMRecord) -> [Result<Vec<u8>, String>; 2] {
    let mut codec = BAMRecordCodec::new(None);
    let (mut stream, mut frame) = (Vec::new(), Vec::new());
    let first = codec.encodeTo(&mut record.clone(), &mut stream);
    let second = codec.encode_borrowed(&mut record.clone(), &mut frame);
    [
        first.map(|()| stream).map_err(|e| e.tell()),
        second.map(|()| frame).map_err(|e| e.tell()),
    ]
}

pub(super) fn output(record: &SAMRecord) -> Result<Vec<u8>, String> {
    let [first, second] = outputs(record);
    assert_eq!(first, second);
    first
}

/// All fields of a record. Reading them decodes them.
pub(super) fn fields(r: &SAMRecord) -> String {
    let tags = text(r.tryGetBinaryAttributes().map(|head| {
        let nodes = head.into_iter().flat_map(|head| head.iter());
        nodes
            .map(|node| (node.tag(), node.value().clone(), node.isUnsignedArray()))
            .collect::<Vec<_>>()
    }));
    let place = (r.getReferenceName(), r.getAlignmentStart());
    let mate = (r.getMateReferenceName(), r.getMateAlignmentStart());
    [
        text(r.tryGetReadName()),
        text(r.getReadNameLength()),
        format!("{place:?} {mate:?} {}", r.getInferredInsertSize()),
        format!("{} {}", r.getFlags(), r.getMappingQuality()),
        text(r.tryGetCigarString()),
        text(r.getCigarLength()),
        text(r.getAlignmentEnd()),
        r.getReadLength().to_string(),
        text(r.tryGetReadBases()),
        text(r.tryGetBaseQualities()),
        tags,
    ]
    .join("\n")
}

/// A call of a method that reads or changes a record.
#[derive(Clone, Debug)]
enum Call {
    Name(String),
    Cigar(Vec<u32>),
    Bases(Vec<u8>),
    ReadString(String),
    Qualities(Vec<u8>),
    Tag(i16, Option<(Item, SAMTagValue, bool)>),
    ClearTags,
    Flags(i32),
    Start(i32),
    MappingQuality(i32),
    Reference(i32),
    Mate(i32, i32),
    InsertSize(i32),
    GetName,
    GetCigar,
    GetBases,
    GetQualities,
    GetEnd,
    GetTag(i16),
    GetTags,
    DecodeAll,
}
use Call::*;

impl Random {
    fn call(&mut self, length: usize) -> Call {
        let key = number(self.key());
        let near = |random: &mut Self| match random.below(8) {
            0 => 0,
            1 => length + 1,
            2 => 1,
            _ => length,
        };
        match self.below(30) {
            0 => {
                let name = self.name();
                Name(name.iter().map(|&b| char::from(b)).collect())
            }
            1 => Cigar(self.cigar(length)),
            2 => {
                let n = near(self);
                let letters: &[u8] = if self.one_in(12) {
                    b"ACG*"
                } else {
                    b"ACGTNacgtn=.MRWSYKVHDB"
                };
                Bases((0..n).map(|_| self.pick(letters)).collect())
            }
            3 => {
                let n = near(self);
                match self.below(3) {
                    0 => ReadString("*".to_owned()),
                    _ => ReadString((0..n).map(|_| self.pick(b"ACGTNacgtn.") as char).collect()),
                }
            }
            4 => {
                let n = near(self);
                Qualities(self.qualities(n))
            }
            5..=8 => {
                let (item, _) = self.item(Style::Usual);
                let (value, unsigned) = item.value(self);
                Tag(key, Some((item, value, unsigned)))
            }
            9 => {
                let (item, _) = self.item(Style::Any);
                let (value, unsigned) = item.value(self);
                Tag(key, Some((item, value, unsigned)))
            }
            10..=12 => Tag(key, None),
            13 => ClearTags,
            14 => Flags(match self.below(12) {
                0 => 65_536,
                1 => 4,
                _ => self.below(4096) as i32,
            }),
            15 => Start(match self.below(12) {
                0 => i32::MAX,
                1 => i32::MIN,
                2 => 0,
                _ => self.below(900_000) as i32,
            }),
            16 => MappingQuality(self.pick(&[0, 60, 127, 128, 255, 256])),
            17 => Reference(self.pick(&[-1, 0, 1, 2, 3])),
            18 => Mate(self.pick(&[-1, 0, 1, 2, 3]), self.below(900_000) as i32),
            19 => InsertSize(self.next() as i32),
            20 => GetName,
            21 => GetCigar,
            22 => GetBases,
            23 => GetQualities,
            24 => GetEnd,
            25..=27 => GetTag(key),
            28 => GetTags,
            _ => DecodeAll,
        }
    }
}

macro_rules! call {
    ($call:expr, $record:expr, $name:ident, $bases:ident, $quals:ident, $clear:ident) => {
        match $call {
            Name(name) => text(Ok::<_, Infallible>($record.setReadName(name.as_str()))),
            Cigar(cigar) => text(Ok::<_, Infallible>(
                $record.setCigarString(cigar_text(cigar).as_str()),
            )),
            Bases(bases) => text(Ok::<_, Infallible>($record.setReadBases(bases.clone()))),
            ReadString(bases) => text(Ok::<_, Infallible>($record.setReadString(bases.as_str()))),
            Qualities(quals) => text(Ok::<_, Infallible>($record.setBaseQualities(quals.clone()))),
            Tag(key, None) => text($record.setAttribute(*key, None)),
            Tag(key, Some((_, value, unsigned))) => {
                text($record.setAttributeWithSign(*key, Some(value.clone()), *unsigned))
            }
            ClearTags => text($record.$clear()),
            Flags(n) => text(Ok::<_, Infallible>($record.setFlags(*n))),
            Start(n) => text(Ok::<_, Infallible>($record.setAlignmentStart(*n))),
            MappingQuality(n) => text(Ok::<_, Infallible>($record.setMappingQuality(*n))),
            Reference(n) => text($record.setReferenceIndex(*n)),
            Mate(index, start) => {
                $record.setMateAlignmentStart(*start);
                text($record.setMateReferenceIndex(*index))
            }
            InsertSize(n) => text(Ok::<_, Infallible>($record.setInferredInsertSize(*n))),
            GetName => text($record.$name()),
            GetCigar => text($record.getCigarOrNull()),
            GetBases => text($record.$bases()),
            GetQualities => text($record.$quals()),
            GetEnd => text($record.getAlignmentEnd()),
            GetTag(key) => text($record.getAttribute(*key)),
            GetTags => text($record.getAttributes().map(|tags| format!("{tags:?}"))),
            DecodeAll => text($record.eagerDecode()),
        }
    };
}

impl Call {
    /// A CIGAR that is not decoded yet can take a new tag CG as its long form. With another
    /// number of bases it is not recognised as the short form, and a new CIGAR leaves the tag
    /// of the old one in the list.
    fn depends_on_decoding(&self, frame: &Frame) -> bool {
        match self {
            Tag(CG, Some(_)) => true,
            Cigar(_) | Bases(_) | ReadString(_) => frame.tags.windows(2).any(|pair| pair == b"CG"),
            _ => false,
        }
    }
    fn sam(&self, r: &mut SAMRecord) -> String {
        call!(
            self,
            r,
            tryGetReadName,
            tryGetReadBases,
            tryGetBaseQualities,
            tryClearAttributes
        )
    }
    fn bam(&self, r: &mut BAMRecord) -> String {
        call!(
            self,
            r,
            getReadName,
            getReadBases,
            getBaseQualities,
            clearAttributes
        )
    }
    fn model(&self, m: &mut Model) {
        let block = m.block.take();
        match self {
            Name(name) => m.name = name.chars().map(|c| c as u8).collect(),
            Cigar(cigar) => m.cigar = cigar.clone(),
            Bases(bases) => m.set_bases(bases.clone()),
            ReadString(bases) if bases == "*" => {
                // This assignment goes around the setter of BAMRecord.
                m.bases = Vec::new();
                m.length = if m.length_of_frame { m.length } else { 0 };
                m.block = block;
            }
            ReadString(bases) => {
                m.set_bases(bases.to_ascii_uppercase().replace('.', "N").into_bytes());
            }
            Qualities(quals) => m.quals = quals.clone(),
            Tag(key, value) => m.set_tag(*key, value.as_ref().map(|(item, ..)| item.clone())),
            ClearTags => m.tags = List::default(),
            Flags(n) => (m.flags, m.block) = (*n, block),
            Start(n) => (m.start, m.block) = (*n, block),
            MappingQuality(n) => (m.mapq, m.block) = (*n, block),
            Reference(n) => (m.reference, m.block) = (*n, block),
            Mate(index, start) => (m.mate, m.mate_start, m.block) = (*index, *start, block),
            InsertSize(n) => (m.insert, m.block) = (*n, block),
            // eagerDecode drops the encoded form.
            DecodeAll => (),
            _ => m.block = block,
        }
    }
}

/// Run random calls on a `BAMRecord`, on the record that a reader makes of it, on a decoded
/// record and on the model, and compare what they return and what is written.
struct Trial {
    policy: ValidationStringency,
    /// Decodes on demand like HTSJDK's class, in code of its own.
    lazy: BAMRecord,
    fast: SAMRecord,
    /// Everything is decoded, for SILENT and an undamaged frame.
    others: Option<(SAMRecord, Model)>,
    damaged: bool,
    calls: Vec<Call>,
    frame: Frame,
    bytes: Vec<u8>,
}

impl Trial {
    fn new(
        random: &mut Random,
        header: &Arc<SAMFileHeader>,
        frame: Frame,
        policy: ValidationStringency,
        damaged: bool,
    ) -> Self {
        let mut bytes = frame.bytes();
        if damaged {
            random.damage(&mut bytes);
        }
        let lazy = decode(&bytes, header, policy);
        // The time of the decoding matters if it validates the CIGAR.
        let others = (!damaged && policy == SILENT)
            .then(|| Some((plain(&lazy).ok()?, Model::new(&frame)?)))
            .flatten();
        Self {
            policy,
            fast: lazy.clone().intoReaderRecord().unwrap(),
            lazy,
            others,
            damaged,
            calls: Vec::new(),
            frame,
            bytes,
        }
    }
    fn context(&self) -> String {
        let bytes = &self.bytes[..self.bytes.len().min(1000)];
        let frame = (self.bytes.len() < 1000).then_some(&self.frame);
        format!("{:?} {:?}\n{frame:?}\n{bytes:?}", self.policy, self.calls)
    }
    fn call(&mut self, call: Call) {
        if call.depends_on_decoding(&self.frame) {
            self.others = None;
        }
        self.calls.push(call.clone());
        let result = call.sam(&mut self.fast);
        assert_eq!(result, call.bam(&mut self.lazy), "{}", self.context());
        if let Some((plain, model)) = &mut self.others {
            let expected = call.sam(plain);
            call.model(model);
            assert_eq!(result, expected, "{}", self.context());
        }
    }
    fn compare_lazy(&self, fast: &SAMRecord, mut lazy: BAMRecord) {
        // The encoder for BAMRecord does not know the length that this call keeps.
        let keeps = |c: &Call| matches!(c, ReadString(s) if s == "*");
        if self.calls.iter().any(keeps) {
            return;
        }
        let mut out = Vec::new();
        let result = BAMRecordCodec::new(None).encodeBAMTo(&mut lazy, &mut out);
        let result = result.map(|()| out).map_err(|e| e.tell());
        // With LENIENT and STRICT the first look at the CIGAR reads the name, and fails if that
        // is damaged. The encoder for SAMRecord does not notice: a reader has validated the
        // record before, and has failed there.
        let no_name = |e: &String| e.contains("StringIndexOutOfBoundsException");
        if self.policy != SILENT
            && fast.tryGetReadName().is_err()
            && result.as_ref().is_err_and(no_name)
        {
            return;
        }
        for output in outputs(fast) {
            if self.damaged && output.is_err() {
                // That encoder reads the bases before the qualities.
                assert!(result.is_err(), "{output:?} {}", self.context());
            } else {
                assert!(
                    output == result,
                    "{output:?}\n{result:?}\n{}",
                    self.context()
                );
            }
        }
    }
    /// Whether a frame is written, and whether it has the old encoded form.
    fn compare(&self) -> Option<(bool, bool)> {
        self.compare_lazy(&self.fast, self.lazy.clone());
        let (plain, model) = self.others.as_ref()?;
        let expected = model.encode();
        let written = output(&self.fast);
        assert!(
            written.as_ref().ok() == expected.as_ref(),
            "{}",
            self.context()
        );
        if model.block.is_none() {
            assert!(written == output(plain), "{}", self.context());
        }
        // Reading the fields decodes them, so a clone does it: calls can follow.
        let fields = [fields(&self.fast.clone()), fields(plain)];
        assert_eq!(fields[0], fields[1], "{}", self.context());
        Some((expected.is_some(), model.block.is_some()))
    }
}

#[test]
fn records_are_written_like_by_a_model_after_random_calls() {
    let header = header();
    let mut random = Random::new(1);
    let (mut same, mut changed, mut failed) = (0, 0, 0);
    for _ in 0..rounds(1500) {
        let policy = random.pick(&[SILENT, SILENT, SILENT, LENIENT, STRICT]);
        let style = random.style();
        let frame = random.frame(style);
        let length = frame.length as usize;
        let damaged = random.one_in(4);
        let mut trial = Trial::new(&mut random, &header, frame, policy, damaged);
        // A copy keeps its state, whatever happens to the original.
        let mut copies = Vec::new();
        let most = random.pick(&[1, 4, 12]);
        for _ in 0..random.below(most + 1) {
            if random.one_in(8) {
                copies.push((trial.fast.clone(), trial.lazy.clone()));
            }
            let call = random.call(length);
            trial.call(call);
        }
        for (fast, lazy) in copies {
            trial.compare_lazy(&fast, lazy);
        }
        match trial.compare() {
            Some((false, _)) => failed += 1,
            Some((true, true)) => same += 1,
            Some((true, false)) => changed += 1,
            None => (),
        }
    }
    assert!(
        same > 100 && changed > 100 && failed > 20,
        "{same} {changed} {failed}"
    );
}

impl Random {
    /// A look at one of these tags, or an edit
    fn tag_call(&mut self, keys: &[i16]) -> Call {
        let key = self.pick(keys);
        let bounds = [0, 0x7f, 0x80, 0xff, 0x100, 0x7fff, 0x8000, 0xffff, 0x1_0000];
        let text = |text: String| {
            let value = SAMTagValue::from(text.as_str());
            (Item::Text(text.into_bytes()), value, false)
        };
        match self.below(12) {
            0..=3 => {
                let n = self.pick(&bounds) * self.pick(&[1, 1, -1]) - self.pick(&[0, 1]);
                Tag(
                    key,
                    Some((Item::Int(n), SAMTagValue::Integer(n as i32), false)),
                )
            }
            4 => {
                let key = if self.one_in(8) { CG } else { key };
                let end = self.pick(&["", "", "", "\0", "\0z"]);
                Tag(key, Some(text("x".repeat(self.below(5)) + end)))
            }
            // Two of them do not fit into the encoded form.
            5 if self.one_in(6) => Tag(key, Some(text("y".repeat(40_000)))),
            5 | 6 => Tag(key, None),
            7 => GetTags,
            _ => GetTag(key),
        }
    }
}

/// Few tags, so that each is edited and read many times. An edit follows a look at the same tag or
/// at another one, and clones go away between the edits.
/// What the getters of a new CIGAR return: twice on one record, and then its text. The block
/// ends after ten bytes, and the name in it has 19 or 9.
fn new_cigar(name_size: u8, policy: ValidationStringency, cigar: &str) -> [[String; 5]; 2] {
    let mut bytes = Vec::new();
    for n in [
        42,
        0,
        99,
        60 << 8 | i32::from(name_size),
        163 << 16,
        0,
        0,
        199,
        0,
    ] {
        bytes.extend(i32::to_le_bytes(n));
    }
    bytes.extend(b"nnnnnnnnn\0");
    let mut lazy = decode(&bytes, &header(), policy);
    lazy.setCigarString(cigar);
    let fast = lazy.clone().intoReaderRecord().unwrap();
    macro_rules! ask {
        ($record:ident, $clear:ident) => {{
            macro_rules! twice {
                ($r:ident => $call:expr) => {{
                    #[allow(unused_mut)]
                    let mut $r = $record.clone();
                    let answers = [text($call), text($call)].join(" | ");
                    let text = $r.getCigarString();
                    format!("{answers} | {}", format!("{text:?}").contains(cigar))
                }};
            }
            [
                twice!(r => r.getCigar().map(|c| c.to_string())),
                twice!(r => r.getCigarLength()),
                twice!(r => r.getAlignmentEnd()),
                twice!(r => r.computeIndexingBin()),
                twice!(r => r.$clear()),
            ]
        }};
    }
    [ask!(lazy, clearAttributes), ask!(fast, tryClearAttributes)]
}

/// The expected texts are those of HTSJDK 5.0.0.
/// Observed with HTSJDK: a record whose damaged length nobody looks at is written as it was read.
/// The terms of the block size leave the range of an int, and the sum comes back into it.
#[test]
fn a_record_of_any_length_is_written_as_it_was_read() {
    let mut record = SAMRecord::new(None);
    record.setReadName("r");
    record.setReadString("ACGT");
    record.setBaseQualities(vec![30, 31, 32, 33]);
    record.setReadUnmappedFlag(true);
    record
        .setAttribute(SAMTag::NM, SAMTagValue::Integer(3))
        .unwrap();
    let good = output(&record).unwrap();
    assert_eq!(good.len(), 48);
    let (least, most) = (i32::MIN, i32::MAX);
    let near = [-1_431_655_900, -1_431_655_700, 1_431_655_800];
    for length in [4, -1, -2, least, least + 1, most, most - 1]
        .into_iter()
        .chain(near)
    {
        let mut bytes = good.clone();
        bytes[20..24].copy_from_slice(&length.to_le_bytes());
        let read = BAMRecordCodec::decode_spill(&mut &bytes[..], &header());
        let mut read = read.unwrap().expect("a record");
        read.setValidationStringency(SILENT);
        assert_eq!(output(&read), Ok(bytes.clone()), "length {length}");
        if length != 4 {
            // No tag can be read, so none can be set, and the data stay as they are.
            assert!(read
                .setAttribute(SAMTag::NH, SAMTagValue::Integer(1))
                .is_err());
            assert_eq!(output(&read), Ok(bytes), "length {length} after an edit");
        }
    }
}

#[test]
fn a_new_cigar_is_validated_with_the_name_in_the_record() {
    const NO_NAME: &str =
        "java.lang.StringIndexOutOfBoundsException: Some(\"offset 0, count 19, length 10\")";
    let same = |values: [&str; 5]| values.map(|v| format!("{v} | {v} | true"));
    let first = |error: &str, values: [&str; 5]| values.map(|v| format!("{error} | {v} | true"));
    let values = ["\"37M\"", "1", "136", "4681", "()"];
    for (policy, unreadable) in [
        (STRICT, first(NO_NAME, values)),
        (LENIENT, first(NO_NAME, values)),
        (SILENT, same(values)),
    ] {
        for found in new_cigar(20, policy, "37M") {
            assert_eq!(found, unreadable, "{policy:?}");
        }
        // Its text stays as it was set.
        for found in new_cigar(20, policy, "037M") {
            assert_eq!(found, unreadable, "{policy:?}");
        }
        for found in new_cigar(10, policy, "37M") {
            assert_eq!(found, same(values), "{policy:?}");
        }
        // The operator is wrong before the name is read.
        let error = "java.lang.IllegalArgumentException: Some(\"Unrecognized CigarOperator: 81\")";
        for found in new_cigar(20, policy, "3Q") {
            assert_eq!(found, same([error; 5]), "{policy:?}");
        }
    }
    let error = "htsjdk.samtools.SAMFormatException: Some(\"SAM validation error: ERROR::INVALID_CIGAR:Read name nnnnnnnnn, No real operator (M|I|D|N) in CIGAR\")";
    for found in new_cigar(10, STRICT, "5S") {
        assert_eq!(found, first(error, ["\"5S\"", "1", "99", "4681", "()"]));
    }
}

#[test]
fn a_line_has_the_new_cigar_as_it_was_set() {
    let header = header();
    let mut random = Random::new(43);
    let bytes = random.frame(Style::Simple).bytes();
    for cigar in ["3Q", "M", "12", "037M", "5S"] {
        let mut lazy = decode(&bytes, &header, STRICT);
        lazy.setCigarString(cigar);
        let line = lazy.getSAMString().unwrap();
        assert_eq!(line.split('\t').nth(5), Some(cigar));
        let record = lazy.clone().intoReaderRecord().unwrap();
        assert_eq!(record.getSAMString().unwrap(), line);
    }
}

#[test]
fn tags_are_those_of_a_model_between_their_edits() {
    let header = header();
    let mut random = Random::new(41);
    let (mut encoded, mut listed) = (0, 0);
    for _ in 0..rounds(400) {
        let mut frame = random.frame(Style::Simple);
        let first = random.below(20);
        // In a file, tags may have any order and any width.
        let keys: Vec<_> = (0..1 + random.below(18))
            .map(|i| number([b'A' + ((first + i * 7) % 20) as u8, b'q']))
            .collect();
        frame.tags.clear();
        for key in &keys[..random.below(keys.len() + 1)] {
            frame.tags.extend(key.to_le_bytes());
            frame.tags.extend(random.pick(&[
                &b"c\x05"[..],
                b"C\x05",
                b"C\xc8",
                b"s\x05\0",
                b"S\xff\xff",
                b"i\xff\xff\xff\xff",
                b"Zgroup\0",
                b"Z\0",
            ]));
        }
        let mut trial = Trial::new(&mut random, &header, frame, SILENT, false);
        for _ in 0..random.below(25) {
            trial.call(random.tag_call(&keys));
            if random.one_in(6) {
                trial.compare();
            }
        }
        match trial.compare() {
            Some((true, true)) => encoded += 1,
            _ => listed += 1,
        }
    }
    assert!(encoded > 10 && listed > 100, "{encoded} {listed}");
}

/// The records are not from a BAM file, and `PackedRecords` has encoded their tags.
#[test]
fn packed_plain_records_are_edited_like_their_lists() {
    let header = header();
    let mut random = Random::new(43);
    let mut packed = 0;
    for _ in 0..rounds(400) {
        let mut list = SAMRecord::new(Some(Arc::clone(&header)));
        list.setReadName("read");
        list.setReadString("ACGT");
        list.setBaseQualityString("IIII").unwrap();
        list.setReferenceIndex(0).unwrap();
        list.setMateReferenceIndex(1).unwrap();
        list.setAlignmentStart(7);
        list.setCigarString("4M");
        let keys: Vec<_> = (0..1 + random.below(18))
            .map(|i| number([b'A' + i as u8, b'q']))
            .collect();
        for _ in 0..random.below(20) {
            random.tag_call(&keys).sam(&mut list);
        }
        let mut records = PackedRecords::new();
        if !records.push(&list) {
            continue;
        }
        packed += 1;
        let mut own = RecordUnpacker::new().unpack(&records, 0).clone();
        let mut calls = Vec::new();
        for _ in 0..random.below(20) {
            let call = random.tag_call(&keys);
            calls.push(call.clone());
            let results = [call.sam(&mut own), call.sam(&mut list)];
            assert_eq!(results[0], results[1], "{calls:?}");
            if random.one_in(6) {
                assert_eq!(output(&own), output(&list), "{calls:?}");
            }
        }
        assert_eq!(output(&own), output(&list), "{calls:?}");
        assert_eq!(fields(&own), fields(&list), "{calls:?}");
    }
    assert!(packed > 100, "{packed}");
}

/// A CIGAR of more than 65,535 operators is stored in the tag CG.
#[test]
fn long_cigars_are_read_from_their_tag_and_written_to_it() {
    let header = header();
    let mut random = Random::new(2);
    let mut written = 0;
    for i in 0..rounds(6) {
        let mut frame = random.frame(Style::Usual);
        let count = 65_535 + random.below(3);
        // Bases and gaps in turn
        let long: Vec<u32> = (0..count)
            .map(|i| if i % 2 == 0 { 16 } else { 34 })
            .collect();
        let length = count.div_ceil(2);
        frame.reference = 1;
        frame.length = length as i32;
        frame.bases = vec![0x11; length.div_ceil(2)];
        frame.quals = vec![30; length];
        let span = (length + count / 2 * 2 + random.below(20) / 19) as u32;
        frame.cigar = vec![(length as u32) << 4 | 4, span << 4 | 3];
        let words = long.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut tags = List::read(&frame.tags).unwrap();
        let kind = random.pick(b"iiiIs");
        tags.insert(number(*b"CG"), Item::Array(kind, words));
        frame.tags = tags.write();
        let mut trial = Trial::new(&mut random, &header, frame, SILENT, false);
        for _ in 0..random.below(4) * (i % 2) {
            let call = random.call(length);
            trial.call(call);
        }
        written += usize::from(trial.compare().is_some_and(|(written, _)| written));
    }
    assert!(written > 1, "{written}");
}

/// HTSJDK writes the encoded form of a record after an edit of an array in place, until a
/// setter makes this form invalid. Then the edited values are written.
#[test]
fn edits_in_place_are_written_like_by_a_model() {
    let header = header();
    let mut random = Random::new(3);
    let (mut old, mut new) = (0, 0);
    for _ in 0..rounds(1000) {
        let style = random.style();
        let frame = random.frame(style);
        let length = frame.length as usize;
        let lazy = decode(&frame.bytes(), &header, SILENT);
        let (Ok(mut plain), Some(mut model)) = (plain(&lazy), Model::new(&frame)) else {
            continue;
        };
        let mut fast = lazy.intoReaderRecord().unwrap();
        let mut steps = Vec::new();
        for _ in 0..1 + random.below(6) {
            let value = random.below(60) as u8;
            let at = random.below(length.max(1));
            match random.below(6) {
                0 if at < model.bases.len() => {
                    let base = random.pick(b"ACGTN=");
                    for record in [&mut fast, &mut plain] {
                        record.getReadBasesMut().unwrap()[at] = base;
                    }
                    model.bases[at] = base;
                    steps.push(format!("base {at}"));
                }
                1 if at < model.quals.len() => {
                    for record in [&mut fast, &mut plain] {
                        record.getBaseQualitiesMut().unwrap()[at] = value;
                    }
                    model.quals[at] = value;
                    steps.push(format!("quality {at}"));
                }
                2 | 3 => {
                    let key = number(random.key());
                    let Some(bytes) = model.tags.array_mut(key) else {
                        continue;
                    };
                    let mut changed = 0;
                    for record in [&fast, &plain] {
                        changed += match record.getAttribute(key).unwrap().unwrap() {
                            SAMTagValue::ByteArray(a) if !a.is_empty() => {
                                a.set(0, value).unwrap();
                                1
                            }
                            SAMTagValue::ShortArray(a) if !a.is_empty() => {
                                a.set(0, i16::from(value)).unwrap();
                                2
                            }
                            SAMTagValue::IntArray(a) if !a.is_empty() => {
                                a.set(0, i32::from(value)).unwrap();
                                4
                            }
                            _ => 0,
                        };
                    }
                    let value = [value, 0, 0, 0];
                    bytes[..changed / 2].copy_from_slice(&value[..changed / 2]);
                    steps.push(format!("array {key}"));
                }
                4 => {
                    let call = random.call(length);
                    if call.depends_on_decoding(&frame) {
                        continue;
                    }
                    assert_eq!(call.sam(&mut fast), call.sam(&mut plain));
                    call.model(&mut model);
                    steps.push(format!("{call:?}"));
                }
                _ => (),
            }
        }
        let written = output(&fast);
        let expected = model.encode();
        assert_eq!(written.ok(), expected, "{steps:?}\n{frame:?}");
        assert_eq!(fields(&fast), fields(&plain), "{steps:?}\n{frame:?}");
        match model.block {
            Some(_) => old += 1,
            None => new += 1,
        }
    }
    assert!(old > 100 && new > 100, "{old} {new}");
}

type Strings<'a> = Vec<(i16, Option<&'a str>)>;

/// `try_insert_bam_strings_with_buffer` and `try_stage_bam_program`
#[test]
fn staged_strings_equal_calls_of_set_attribute() {
    let header = header();
    let mut random = Random::new(4);
    let (mut inserted, mut staged, mut refused) = (0, 0, 0);
    let (mut edited, mut packs) = (0, 0);
    let mut scratch = b"rest of the record before".to_vec();
    for _ in 0..rounds(2500) {
        let style = random.pick(&[Style::Simple, Style::Simple, Style::Simple, Style::Any]);
        let frame = random.frame(style);
        let policy = if random.one_in(12) { STRICT } else { SILENT };
        let mut trial = Trial::new(&mut random, &header, frame, policy, false);
        if random.one_in(4) {
            let call = random.call(trial.frame.length as usize);
            trial.call(call);
        }
        let Some((mut plain, mut model)) = trial.others.take() else {
            // Damaged tags or another stringency: the functions have to refuse.
            let before = trial.fast.clone();
            let edit = [(number(*b"~a"), Some("x"))];
            assert!(!trial
                .fast
                .try_insert_bam_strings_with_buffer(&edit, &mut scratch));
            assert!(trial
                .fast
                .try_stage_bam_program("x", &mut scratch)
                .is_none());
            assert_eq!(output(&trial.fast), output(&before));
            assert_eq!(fields(&trial.fast), fields(&before));
            continue;
        };
        for _ in 0..1 + random.below(2) {
            let context = trial.context();
            let fast = &mut trial.fast;
            // A second owner of the encoded form keeps the old one.
            let before = fast.clone();
            let kept = random.one_in(2).then(|| fast.clone());
            let old = output(&before);
            let accepted;
            let edits: Strings;
            let texts: Vec<_> = (0..3).map(|_| random.value_text()).collect();
            if random.one_in(2) {
                let mut keys: Vec<_> = texts.iter().map(|_| number(random.key())).collect();
                if !random.one_in(10) {
                    keys.sort_unstable();
                    keys.dedup();
                }
                keys.truncate(random.below(4));
                let values = texts
                    .iter()
                    .map(|t| (!random.one_in(4)).then_some(t.as_str()));
                edits = keys.into_iter().zip(values).collect();
                accepted = fast.try_insert_bam_strings_with_buffer(&edits, &mut scratch);
                inserted += usize::from(accepted);
            } else {
                edits = vec![(number(*b"DT"), None), (number(*b"PG"), Some(&texts[0]))];
                let copy = before;
                let sole = kept.is_none();
                let state = (output(&copy), fields(&copy));
                drop(copy);
                let group = fast
                    .try_stage_bam_program(&texts[0], &mut scratch)
                    .map(|group| group.map(str::to_owned));
                accepted = group.is_some();
                staged += usize::from(accepted);
                if let Some(group) = group {
                    assert!(sole, "{edits:?} {context}");
                    let expected = plain.getStringAttribute(number(*b"RG"));
                    assert_eq!(group.as_deref(), expected.unwrap(), "{edits:?} {context}");
                } else {
                    assert_eq!(
                        state,
                        (output(fast), fields(&fast.clone())),
                        "{edits:?} {context}"
                    );
                }
            }
            if let Some(kept) = kept {
                assert_eq!(output(&kept), old, "{edits:?} {context}");
            }
            if !accepted {
                refused += 1;
                assert_eq!(output(fast), old, "{edits:?} {context}");
                assert_eq!(fields(&fast.clone()), fields(&plain), "{edits:?} {context}");
                break;
            }
            for &(key, value) in &edits {
                // None says that the tag is absent, and a string must not replace a tag.
                assert_eq!(
                    plain.getAttribute(key).unwrap(),
                    None,
                    "{edits:?} {context}"
                );
                // Java's caller has a call of setAttribute for it too, with null.
                plain
                    .setAttribute(key, value.map(SAMTagValue::from))
                    .unwrap();
                model.set_tag(key, value.map(|text| Item::Text(text.bytes().collect())));
            }
            let flags = random.below(4096) as i32;
            fast.setFlags(flags);
            plain.setFlags(flags);
            model.flags = flags;
            let written = output(fast).ok();
            assert_eq!(written, model.encode(), "{edits:?} {context}");
            assert_eq!(written, output(&plain).ok(), "{edits:?} {context}");
            assert_eq!(fields(&fast.clone()), fields(&plain), "{edits:?} {context}");
            if random.one_in(2) {
                let (edit, packed) = random.edit_in_place(fast, &mut plain, Some(&mut model));
                edited += 1;
                packs += usize::from(packed);
                let written = output(fast).ok();
                assert_eq!(written, model.encode(), "{edit} {edits:?} {context}");
                assert_eq!(written, output(&plain).ok(), "{edit} {edits:?} {context}");
                let seen = fields(&fast.clone());
                assert_eq!(seen, fields(&plain), "{edit} {edits:?} {context}");
            }
        }
    }
    let counts = [inserted, staged, refused, edited];
    assert!(counts.iter().all(|&n| n > 100), "{counts:?}");
    assert!(packs > 20, "{packs}");
}

/// What a tool does with the setters, and the staged edit that it can try first.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Staged {
    Group,
    TwoStrings,
    AppendGroup,
    Mask,
    Trim,
    FinalProgram,
    Editor,
    ReplaceProgram,
    WithoutDt,
}
const STAGED: [Staged; 9] = [
    Staged::Group,
    Staged::TwoStrings,
    Staged::AppendGroup,
    Staged::Mask,
    Staged::Trim,
    Staged::FinalProgram,
    Staged::Editor,
    Staged::ReplaceProgram,
    Staged::WithoutDt,
];

/// The edits of a final pass over disposable records
#[test]
fn staged_edits_of_a_final_pass_write_what_the_setters_write() {
    let header = header();
    let mut random = Random::new(1812);
    let mut counts = [[0usize; 2]; STAGED.len()];
    let mut wide = 0;
    let mut scratch = b"rest of the record before".to_vec();
    let mut editor = BAMProgramEditor::new("editor");
    for _ in 0..rounds(9000) {
        let style = random.pick(&[Style::Simple, Style::Simple, Style::Usual, Style::Any]);
        let mut frame = random.frame(style);
        let which = random.below(STAGED.len());
        let staged = STAGED[which];
        let mut keys: Vec<_> = random.many(9, |random| random.key());
        if random.one_in(3) {
            keys.push(*b"PG");
        }
        if !random.one_in(6) {
            keys.sort_unstable_by_key(|&key| number(key));
            keys.dedup();
        }
        if random.one_in(2) {
            // Other tags in this order, some of them long.
            frame.tags.clear();
            for key in keys {
                frame.tags.extend(key);
                if key == *b"PG" {
                    frame.tags.extend(b"Zold\0");
                } else if random.one_in(3) {
                    frame.tags.push(b'Z');
                    frame
                        .tags
                        .extend(vec![b'x'; random.pick(&[3, 60, 130, 299])]);
                    frame.tags.push(0);
                } else {
                    frame.tags.extend(random.item(style).1);
                }
            }
        }
        let bytes = frame.bytes();
        let lazy = decode(&bytes, &header, SILENT);
        let Ok(mut plain) = plain(&lazy) else {
            continue;
        };
        let mut fast = lazy.intoReaderRecord().unwrap();
        let context = format!("{staged:?} {frame:?}");
        let before = output(&fast);
        let length = frame.length as usize;
        let tag = |key: &[u8; 2]| number(*key);
        let text = |value: &str| Some(SAMTagValue::from(value));
        let absent = |record: &SAMRecord, key: &[u8; 2]| {
            assert_eq!(
                record.getAttribute(number(*key)).unwrap(),
                None,
                "{context}"
            );
        };
        let mut group = None;
        let accepted = match staged {
            Staged::Group | Staged::AppendGroup => {
                let accepted = if staged == Staged::Group {
                    fast.try_insert_bam_read_group("rg", &mut scratch)
                } else {
                    fast.try_append_missing_read_group("rg")
                };
                if accepted {
                    absent(&plain, b"RG");
                    plain.setAttribute(tag(b"RG"), text("rg")).unwrap();
                }
                accepted
            }
            Staged::TwoStrings => {
                let edits = [(tag(b"XQ"), "a"), (tag(b"zz"), "")];
                let accepted = fast.try_insert_unordered_bam_strings(&edits, &mut scratch);
                if accepted {
                    for (key, value) in edits {
                        assert_eq!(plain.getAttribute(key).unwrap(), None, "{context}");
                        plain.setAttribute(key, text(value)).unwrap();
                    }
                }
                accepted
            }
            Staged::Mask => {
                let ranges: Vec<_> = (0..1 + random.below(3))
                    .map(|_| {
                        let start = random.below(length + 1);
                        (start, start + random.below(length + 1 - start))
                    })
                    .collect();
                let wire: Vec<_> = ranges.iter().map(|r| (r.0 as i32, r.1 as i32)).collect();
                let which = random.below(4);
                let (mask_bases, mask_quals) = (which & 1 != 0, which & 2 != 0);
                let accepted =
                    fast.try_mask_bam_ranges(&wire, mask_bases, mask_quals, &mut scratch);
                if accepted {
                    let mut bases = plain.getReadBases().unwrap().to_vec();
                    let mut quals = plain.getBaseQualities().unwrap().to_vec();
                    for &(start, end) in &ranges {
                        if mask_bases {
                            bases[start..end].fill(b'N');
                        }
                        if mask_quals {
                            quals[start..end].fill(0);
                        }
                    }
                    plain.setReadBases(bases);
                    plain.setBaseQualities(quals);
                }
                accepted
            }
            Staged::Trim if length > 1 => {
                let start = random.below(length);
                let kept = 1 + random.below(length - start);
                let words = match random.below(3) {
                    0 => random.cigar(kept),
                    _ => vec![(kept as u32) << 4],
                };
                let mut row = SAMRecord::new(None);
                row.setCigarString(cigar_text(&words).as_str());
                let cigar = row.getCigar().unwrap().clone();
                let trimmed =
                    fast.try_trim_bam_for_output(start, kept, cigar.clone(), &mut scratch);
                if let Err(back) = &trimmed {
                    assert_eq!(back, &cigar, "{context}");
                } else {
                    for key in [b"BI", b"BD"] {
                        absent(&plain, key);
                    }
                    let end = start + kept;
                    let bases = plain.getReadBases().unwrap()[start..end].to_vec();
                    let quals = plain.getBaseQualities().unwrap()[start..end].to_vec();
                    plain.setReadBases(bases);
                    plain.setBaseQualities(quals);
                    plain.setCigar(cigar);
                    plain.setAlignmentStart(plain.getAlignmentStart());
                }
                trimmed.is_ok()
            }
            Staged::Trim => continue,
            Staged::FinalProgram | Staged::Editor => {
                let program = random.pick(&["", "editor"]);
                let (found, program) = if staged == Staged::Editor {
                    (editor.stage(&mut fast), "editor")
                } else {
                    (
                        fast.try_stage_final_bam_program(program, &mut scratch),
                        program,
                    )
                };
                group = found.map(|group| group.map(str::to_owned));
                if group.is_some() {
                    absent(&plain, b"PG");
                    absent(&plain, b"DT");
                    plain.setAttribute(tag(b"DT"), None).unwrap();
                    plain.setAttribute(tag(b"PG"), text(program)).unwrap();
                    wide += usize::from(frame.tags.len() > 256);
                }
                group.is_some()
            }
            Staged::ReplaceProgram => {
                let found = fast.try_replace_bam_program("old", "new.1", &mut scratch);
                group = found.map(|group| group.map(str::to_owned));
                if group.is_some() {
                    absent(&plain, b"DT");
                    assert_eq!(
                        plain.getAttribute(tag(b"PG")).unwrap(),
                        text("old").as_ref()
                    );
                    plain.setAttribute(tag(b"PG"), text("new.1")).unwrap();
                }
                group.is_some()
            }
            Staged::WithoutDt => {
                let found = fast.try_stage_bam_without_dt(&mut scratch);
                group = found.map(|group| group.map(str::to_owned));
                if group.is_some() {
                    absent(&plain, b"DT");
                    plain.setAttribute(tag(b"DT"), None).unwrap();
                }
                group.is_some()
            }
        };
        if let Some(group) = group {
            let expected = plain.getStringAttribute(tag(b"RG")).unwrap();
            assert_eq!(group.as_deref(), expected, "{context}");
        }
        counts[which][usize::from(accepted)] += 1;
        if accepted {
            assert_eq!(output(&fast), output(&plain), "{context}");
        } else {
            assert_eq!(output(&fast), before, "{context}");
        }
        assert_eq!(fields(&fast), fields(&plain), "{context}");
    }
    assert!(counts.iter().flatten().all(|&n| n > 50), "{counts:?}");
    assert!(wide > 10, "{wide}");
}

/// Clones, `setReadString("*")` and getters after strings were inserted into the encoded tags.
#[test]
fn clones_and_getters_after_staged_strings_are_those_of_a_model() {
    let header = header();
    let mut random = Random::new(77);
    let mut scratch = Vec::new();
    let mut counts = [0usize; 5];
    for _ in 0..rounds(1500) {
        let frame = random.frame(Style::Simple);
        let mut trial = Trial::new(&mut random, &header, frame, SILENT, false);
        let Some((mut plain, mut model)) = trial.others.take() else {
            continue;
        };
        let context = trial.context();
        let fast = &mut trial.fast;
        let key = number(*b"zz");
        if plain.getAttribute(key).unwrap().is_some()
            || !fast.try_insert_bam_strings_with_buffer(&[(key, Some("v"))], &mut scratch)
        {
            continue;
        }
        plain.setAttribute(key, SAMTagValue::from("v")).unwrap();
        model.set_tag(key, Some(Item::Text(b"v".to_vec())));
        let at = random.below(model.bases.len());
        let base = if model.bases[at] == b'N' { b'A' } else { b'N' };
        let quality = model.quals[at] ^ 1;
        let which = random.below(5);
        match which {
            0 => {
                // A clone that is made before the bases are read decodes its own array, in
                // HTSJDK too: an edit of the original is not written for the clone.
                let copy = fast.clone();
                let untouched = model.clone();
                fast.getReadBasesMut().unwrap()[at] = base;
                model.bases[at] = base;
                assert_eq!(output(&copy).ok(), untouched.encode(), "copy {context}");
                assert_eq!(output(fast).ok(), model.encode(), "original {context}");
            }
            1 => {
                // The other direction: the clone is edited, the original is written.
                let mut copy = fast.clone();
                let untouched = model.clone();
                copy.getBaseQualitiesMut().unwrap()[at] = quality;
                model.quals[at] = quality;
                assert_eq!(output(fast).ok(), untouched.encode(), "original {context}");
                assert_eq!(output(&copy).ok(), model.encode(), "copy {context}");
            }
            2 => {
                // A clone that is made after the array was read shares it.
                let _ = fast.getBaseQualities();
                let copy = fast.clone();
                copy.getBaseQualitiesBuffer().unwrap().edit()[at] = quality;
                model.quals[at] = quality;
                assert_eq!(output(fast).ok(), model.encode(), "original {context}");
                assert_eq!(output(&copy).ok(), model.encode(), "copy {context}");
            }
            3 => {
                fast.setReadString("*");
                plain.setReadString("*");
                ReadString("*".into()).model(&mut model);
                assert_eq!(output(fast).ok(), model.encode(), "star {context}");
                assert_eq!(output(fast), output(&plain), "star {context}");
            }
            _ => {
                // Reading alone, after a sort has packed the record, writes the same bytes.
                let mut records = PackedRecords::new();
                if !records.push(fast) {
                    continue;
                }
                *fast = RecordUnpacker::new().unpack(&records, 0).clone();
                let _ = (fast.getReadBases(), fast.getBaseQualities());
                assert_eq!(output(fast).ok(), model.encode(), "read {context}");
                assert_eq!(fields(&fast.clone()), fields(&plain), "read {context}");
            }
        }
        counts[which] += 1;
    }
    assert!(counts.iter().all(|&n| n > 25), "{counts:?}");
}

impl Random {
    /// Edits a base or a quality of both records in place, which are not empty, and says what it
    /// has done. Before, `fast` may be packed like for a sort. Then the second result is true.
    /// Both records have had a setter called, so HTSJDK writes the edited array.
    fn edit_in_place(
        &mut self,
        fast: &mut SAMRecord,
        plain: &mut SAMRecord,
        model: Option<&mut Model>,
    ) -> (String, bool) {
        let mut records = PackedRecords::new();
        let packed = self.one_in(3) && records.push(fast);
        if packed {
            *fast = RecordUnpacker::new().unpack(&records, 0).clone();
        }
        let (bases, handle) = (self.one_in(2), self.one_in(2));
        // They can have different lengths after a setter.
        let array = if bases {
            plain.getReadBases()
        } else {
            plain.getBaseQualities()
        };
        let at = self.below(array.unwrap().len());
        let value = if bases {
            self.pick(b"ACGTN=")
        } else {
            self.below(60) as u8
        };
        for record in [fast, plain] {
            match (bases, handle) {
                (true, true) => record.getReadBasesBuffer().unwrap().edit()[at] = value,
                (true, false) => record.getReadBasesMut().unwrap()[at] = value,
                (false, true) => record.getBaseQualitiesBuffer().unwrap().edit()[at] = value,
                (false, false) => record.getBaseQualitiesMut().unwrap()[at] = value,
            }
        }
        if let Some(model) = model {
            let array = if bases {
                &mut model.bases
            } else {
                &mut model.quals
            };
            array[at] = value;
        }
        let edit = format!("bases {bases}, handle {handle}, packed {packed}, {at}: {value}");
        (edit, packed)
    }

    fn value_text(&mut self) -> String {
        match self.below(24) {
            0 => String::new(),
            1 => "caf\u{e9}".to_owned(),
            2 => "a\0b".to_owned(),
            3 => "x".repeat(58 + self.below(5)),
            4 => "x".repeat(5000),
            _ => self.text(12).into_iter().map(char::from).collect(),
        }
    }
}

/// `SamPairUtil.setMateInfo`
fn set_mate_info(a: &mut Model, b: &mut Model, with_cigar: bool) {
    let (mc, mq) = (number(*b"MC"), number(*b"MQ"));
    fn flag(m: &mut Model, bit: i32, on: bool) {
        m.flags = if on { m.flags | bit } else { m.flags & !bit };
    }
    fn copy(to: &mut Model, from: &Model) {
        (to.mate, to.mate_start) = (from.reference, from.start);
        flag(to, 32, from.flags & 16 != 0);
        flag(to, 8, from.unmapped());
    }
    let cigar = |m: &Model| {
        let text = Item::Text(cigar_text(&m.cigar).into_bytes());
        (with_cigar && !m.unmapped()).then_some(text)
    };
    let quality = |m: &Model| Some(Item::Int(i64::from(m.mapq)));
    match (a.unmapped(), b.unmapped()) {
        (false, false) => {
            copy(a, b);
            copy(b, a);
            a.set_tag(mq, quality(b));
            b.set_tag(mq, quality(a));
            a.set_tag(mc, cigar(b));
            b.set_tag(mc, cigar(a));
        }
        (true, true) => {
            let reverse = [b.flags & 16, a.flags & 16];
            for (to, reverse) in [&mut *a, &mut *b].into_iter().zip(reverse) {
                (to.reference, to.start, to.mate, to.mate_start) = (-1, 0, -1, 0);
                flag(to, 32, reverse != 0);
                flag(to, 8, true);
                to.set_tag(mq, None);
                to.set_tag(mc, None);
            }
        }
        (a_unmapped, _) => {
            let (mapped, unmapped) = if a_unmapped {
                (&mut *b, &mut *a)
            } else {
                (&mut *a, &mut *b)
            };
            (unmapped.reference, unmapped.start) = (mapped.reference, mapped.start);
            copy(mapped, unmapped);
            copy(unmapped, mapped);
            mapped.set_tag(mq, None);
            mapped.set_tag(mc, None);
            unmapped.set_tag(mq, quality(mapped));
            unmapped.set_tag(mc, cigar(mapped));
        }
    }
    let five = |m: &Model| if m.flags & 16 != 0 { m.end() } else { m.start };
    let size = if a.unmapped() || b.unmapped() || a.reference != b.reference {
        0
    } else {
        let (a, b) = (five(a), five(b));
        b.wrapping_sub(a).wrapping_add(if b >= a { 1 } else { -1 })
    };
    (a.insert, b.insert) = (size, size.wrapping_neg());
}

#[test]
fn staged_mate_tags_equal_set_mate_info() {
    let header = header();
    let mut random = Random::new(5);
    let (mut taken, mut other, mut errors, mut edited) = (0, 0, 0, 0);
    let mut scratch = Vec::new();
    for _ in 0..rounds(1500) {
        let policy = random.pick(&[SILENT, SILENT, SILENT, SILENT, SILENT, LENIENT, STRICT]);
        let style = random.pick(&[Style::Simple, Style::Simple, Style::Simple, Style::Any]);
        let mut trials = [0, 1].map(|_| {
            let mut frame = random.frame(style);
            if style == Style::Simple {
                frame.flags &= !4;
            }
            let damaged = random.one_in(12);
            let mut trial = Trial::new(&mut random, &header, frame, policy, damaged);
            if random.one_in(6) {
                let call = random.call(trial.frame.length as usize);
                trial.call(call);
            }
            trial
        });
        let with_cigar = !random.one_in(4);
        let context = trials.each_ref().map(Trial::context).join("\n");
        let context = format!("{with_cigar} {context}");
        let others = trials.each_mut().map(|trial| trial.others.take());
        let mut fast = trials.each_ref().map(|trial| trial.fast.clone());
        let mut general = trials.map(|trial| trial.fast);
        // The records before share the encoded forms with their copies, or not.
        let shared = random
            .one_in(3)
            .then(|| (fast.clone(), fast.each_ref().map(output)));
        let results = {
            let [a, b] = &mut fast;
            let fast =
                SamPairUtil::setMateInfoForBamOutputWithBuffer(a, b, with_cigar, &mut scratch);
            let [a, b] = &mut general;
            let general = SamPairUtil::setMateInfoWithCigar(a, b, with_cigar);
            [fast, general].map(|result| result.map_err(|e| (e.className(), e.to_string())))
        };
        assert_eq!(results[0], results[1], "{context}");
        if let Some((records, old)) = shared {
            assert_eq!(records.each_ref().map(output), old, "{context}");
        }
        if results[0].is_err() {
            errors += 1;
            continue;
        }
        // Only the shortcut keeps an encoded form.
        match fast
            .each_ref()
            .map(|r| r.getVariableBinaryRepresentation().is_some())
        {
            [true, true] => taken += 1,
            _ => other += 1,
        }
        let written = fast.each_ref().map(output);
        assert_eq!(written, general.each_ref().map(output), "{context}");
        let both = [&fast, &general].map(|pair| pair.each_ref().map(fields));
        assert_eq!(both[0], both[1], "{context}");
        let mut models = match others {
            [Some((_, mut a)), Some((_, mut b))] => {
                set_mate_info(&mut a, &mut b, with_cigar);
                assert_eq!(
                    written.map(Result::ok),
                    [a.encode(), b.encode()],
                    "{context}"
                );
                [Some(a), Some(b)]
            }
            _ => [None, None],
        };
        for (i, model) in models.iter_mut().enumerate() {
            let (fast, general) = (&mut fast[i], &mut general[i]);
            let arrays = [general.getReadBases(), general.getBaseQualities()];
            if arrays.iter().any(|a| a.is_none_or(<[u8]>::is_empty)) || random.one_in(2) {
                continue;
            }
            let (edit, _) = random.edit_in_place(fast, general, model.as_mut());
            edited += 1;
            let written = output(fast);
            assert_eq!(written, output(general), "{i} {edit} {context}");
            if let Some(model) = model {
                assert_eq!(written.ok(), model.encode(), "{i} {edit} {context}");
            }
        }
    }
    let counts = [taken, other, errors, edited];
    let enough = taken > 100 && other > 100 && errors > 5 && edited > 100;
    assert!(enough, "{counts:?}");
}

/// Getters in a random order. They return the same for a record that is already decoded.
fn assert_same_getters(random: &mut Random, late: &mut SAMRecord, now: &mut SAMRecord, what: &str) {
    for _ in 0..random.below(5) {
        let call = match random.below(7) {
            0 => GetName,
            1 => GetCigar,
            2 => GetBases,
            3 => GetQualities,
            4 => GetEnd,
            5 => GetTags,
            _ => GetTag(number(random.key())),
        };
        assert_eq!(call.sam(late), call.sam(now), "{call:?} {what}");
    }
    assert_eq!(fields(late), fields(now), "{what}");
}

#[test]
fn deferred_fields_decode_like_at_once() {
    let header = header();
    let mut random = Random::new(6);
    let (mut deferred, mut declined, mut failed) = (0, 0, 0);
    // After a validation: records that stay packed, others, failures
    let mut validated = [[0; 3]; 2];
    for _ in 0..rounds(2400) {
        let style = random.style();
        let frame = random.frame(style);
        let mut bytes = frame.bytes();
        if random.one_in(2) {
            random.damage(&mut bytes);
        }
        let what = format!("{frame:?}\n{bytes:?}");
        for policy in [LENIENT, STRICT] {
            // As the reader does it: a record that fails here is not decoded.
            let mut record = decode(&bytes, &header, policy);
            let (errors, _) = printed(|| SAMRecord::validateFields(&mut record, policy == STRICT));
            let Ok(errors) = errors else { continue };
            if policy == STRICT && errors.is_some() {
                continue;
            }
            let (now, messages) = printed(|| plain(&record));
            let (answer, early) = printed(|| record.can_defer_fields(true));
            let counts = &mut validated[usize::from(policy == STRICT)];
            match answer {
                Err(e) => {
                    counts[2] += 1;
                    assert_eq!(Some(e.tell()), now.err(), "{what}");
                    assert_eq!(early, messages, "{what}");
                }
                Ok(false) => {
                    counts[1] += 1;
                    let (late, rest) = printed(|| plain(&record));
                    assert_eq!(early + &rest, messages, "{what}");
                    assert_eq!(late.as_ref().err(), now.as_ref().err(), "{what}");
                    if let (Ok(late), Ok(now)) = (&late, &now) {
                        assert_eq!(fields(late), fields(now), "{what}");
                    }
                }
                Ok(true) => {
                    counts[0] += 1;
                    assert_eq!(early, messages, "{what}");
                    let mut now = now.unwrap_or_else(|e| panic!("{e} {what}"));
                    let mut late = record.intoReaderRecord().unwrap();
                    let ((), later) =
                        printed(|| assert_same_getters(&mut random, &mut late, &mut now, &what));
                    assert_eq!(later, "", "{what}");
                }
            }
        }
        let record = decode(&bytes, &header, SILENT);
        let now = plain(&record);
        for arrays in [false, true] {
            let mut late = record.clone();
            match late.can_defer_fields(arrays) {
                Err(e) => {
                    failed += 1;
                    assert_eq!(Some(e.tell()), now.as_ref().err().cloned(), "{what}");
                }
                Ok(false) => {
                    declined += 1;
                    // The caller decodes at once, with the same result.
                    let late = plain(&late);
                    assert_eq!(late.as_ref().err(), now.as_ref().err(), "{what}");
                    if let (Ok(late), Ok(now)) = (&late, &now) {
                        assert_eq!(fields(late), fields(now), "{what}");
                    }
                }
                Ok(true) => {
                    deferred += 1;
                    let mut now = now.clone().unwrap_or_else(|e| panic!("{e} {what}"));
                    let mut late = late.intoReaderRecord().unwrap();
                    assert_same_getters(&mut random, &mut late, &mut now, &what);
                }
            }
        }
        // A record of a sort run on disk is not decoded. What is damaged fails where it is read.
        let late = BAMRecordCodec::decode_spill(&mut bytes.as_slice(), &header);
        let mut late = late.unwrap().expect("a record");
        match now {
            Ok(mut now) => assert_same_getters(&mut random, &mut late, &mut now, &what),
            Err(e) => assert_eq!(late.eagerDecode().map_err(|e| e.tell()), Err(e), "{what}"),
        }
    }
    let counts = [deferred, declined, failed];
    assert!(counts.iter().all(|&n| n > 200), "{counts:?}");
    let [[a, b, _], [c, d, _]] = validated;
    assert!(a > 200 && b > 200 && c > 50 && d > 50, "{validated:?}");
}

#[test]
fn only_a_record_as_it_was_read_keeps_fields_packed() {
    let header = header();
    let frame = |cigar: &[u32]| Frame {
        reference: 0,
        start: 99,
        mapq: 60,
        flags: 0,
        mate: -1,
        mate_start: -1,
        insert: 0,
        name: b"read".to_vec(),
        cigar: cigar.to_vec(),
        length: 4,
        bases: vec![0x12, 0x48],
        quals: vec![30; 4],
        tags: b"XXc\x01".to_vec(),
    };
    let simple = [4 << 4];
    let defers = |cigar: &[u32], change: &dyn Fn(&mut BAMRecord)| {
        let mut record = decode(&frame(cigar).bytes(), &header, STRICT);
        change(&mut record);
        record.can_defer_fields(true).unwrap()
    };
    assert!(defers(&simple, &|_| ()));
    assert!(defers(&simple, &|record| {
        let errors = SAMRecord::validateFields(record, true).unwrap();
        assert!(errors.is_none());
    }));
    // The list of the tags is there, or somebody has changed a field.
    assert!(!defers(&simple, &|record| {
        record.asSAMRecord().unwrap();
    }));
    assert!(!defers(&simple, &|record| record.setReadName("other")));
    // S over the whole read and N, but no tag CG: the look for it makes the list.
    assert!(!defers(&[4 << 4 | 4, 9 << 4 | 3], &|_| ()));
}

#[test]
fn check_fields_fails_like_eager_decode() {
    let header = header();
    let mut random = Random::new(26);
    let (mut good, mut failed) = (0, 0);
    for round in 0..rounds(2400) {
        let style = random.style();
        let frame = random.frame(style);
        let mut bytes = frame.bytes();
        if random.one_in(2) {
            random.damage(&mut bytes);
        }
        let what = format!("{frame:?}\n{bytes:?}");
        let record = decode(&bytes, &header, [SILENT, LENIENT, STRICT][round % 3]);
        let Ok(mut late) = record.intoReaderRecord() else {
            continue;
        };
        let mut now = late.clone();
        if random.one_in(2) {
            // Fields that are read before, or whose failure is known
            assert_same_getters(&mut random, &mut late, &mut now, &what);
        }
        let checked = late.check_fields().map_err(|e| e.tell());
        let expected = now.eagerDecode().map_err(|e| e.tell());
        let expected = expected.and_then(|()| {
            let tags = now.tryGetBinaryAttributes();
            tags.map(|_| ()).map_err(|e| e.tell())
        });
        assert_eq!(checked, expected, "{what}");
        good += usize::from(checked.is_ok());
        failed += usize::from(checked.is_err());
        assert_eq!(fields(&late), fields(&now), "{what}");
    }
    assert!(good > 100 && failed > 100, "{good} {failed}");
}

#[test]
fn kept_scalar_tags_are_those_of_the_list() {
    let header = header();
    let mut random = Random::new(41);
    let (mut kept, mut listed, mut failed) = (0, 0, 0);
    for _ in 0..rounds(2400) {
        let style = random.style();
        let frame = random.frame(style);
        let mut bytes = frame.bytes();
        if random.one_in(3) {
            random.damage(&mut bytes);
        }
        let what = format!("{frame:?}\n{bytes:?}");
        let policy = random.pick(&[SILENT, LENIENT, STRICT]);
        let mut pair = [(); 2].map(|()| decode(&bytes, &header, policy));
        // Validation reads some fields before.
        for _ in 0..random.below(3) {
            let call = match random.below(5) {
                0 => GetCigar,
                1 => GetBases,
                2 => GetQualities,
                3 => GetTags,
                _ => GetTag(number(random.key())),
            };
            let [a, b] = pair.each_mut().map(|record| call.bam(record));
            assert_eq!(a, b, "{call:?} {what}");
        }
        let [short, long] = &mut pair;
        let results = [short.eager_decode_with_scalar_tags(), long.eagerDecode()]
            .map(|result| result.map_err(|e| e.tell()));
        assert_eq!(results[0], results[1], "{what}");
        if results[0].is_err() {
            failed += 1;
            continue;
        }
        let [mut short, mut long] = pair.map(|record| record.intoReaderRecord().unwrap());
        let scalar = !frame.tags.is_empty() && ScalarTags::skim(&frame.tags).is_some();
        *if scalar { &mut kept } else { &mut listed } += 1;
        let copy = short.clone();
        assert_eq!(output(&short), output(&long), "{what}");
        let before = output(&copy);
        let keys: Vec<_> = (0..4).map(|_| number(random.key())).collect();
        for _ in 0..random.below(6) {
            let call = random.tag_call(&keys);
            assert_eq!(call.sam(&mut short), call.sam(&mut long), "{call:?} {what}");
        }
        assert_eq!(output(&short), output(&long), "{what}");
        assert_eq!(fields(&short), fields(&long), "{what}");
        assert_eq!(output(&copy), before, "{what}");
    }
    let counts = [kept, listed, failed];
    assert!(counts.iter().all(|&n| n > 200), "{counts:?}");
}

#[test]
fn packed_bases_are_those_of_the_getters() {
    let header = header();
    let mut random = Random::new(42);
    let (mut seen, mut edited, mut refused) = (0, 0, 0);
    for _ in 0..rounds(4000) {
        let style = random.style();
        let frame = random.frame(style);
        let length = frame.length as usize;
        let mut bytes = frame.bytes();
        if random.one_in(4) {
            random.damage(&mut bytes);
        }
        let mut record = decode(&bytes, &header, SILENT);
        if random.one_in(2) {
            // Validation reads the qualities, and seldom the bases.
            GetQualities.bam(&mut record);
        }
        if random.one_in(6) {
            GetBases.bam(&mut record);
        }
        let Ok(mut record) = record.intoReaderRecord() else {
            continue;
        };
        let mut calls = Vec::new();
        let mut copy = None;
        for _ in 0..random.below(4) {
            let call = match random.below(8) {
                0 => GetBases,
                1 => GetQualities,
                2 | 3 => Qualities(random.qualities(length)),
                4 => Tag(number(random.key()), None),
                _ => random.call(length),
            };
            call.sam(&mut record);
            calls.push(call);
            match random.below(12) {
                0 => record.setReadBases(None),
                1 => record.setBaseQualities(None),
                2 => copy = Some(record.clone()),
                3 | 4 => {
                    // An edit in place, which the copy sees as well
                    if let Some(mut scores) = record.getBaseQualitiesMut() {
                        if let Some(score) = scores.first_mut() {
                            *score ^= 7;
                        }
                    }
                }
                _ => {}
            }
        }
        for record in [Some(record), copy].into_iter().flatten() {
            let what = || format!("{calls:?}\n{frame:?}\n{bytes:?}");
            let Some((packed, scores)) = record.packed_bases_and_qualities() else {
                refused += 1;
                continue;
            };
            let codes = packed.iter().flat_map(|b| [b >> 4, b & 15]);
            let letters = codes.map(|code| b"=ACMGRSVTWYHKDBN"[usize::from(code)]);
            let bases: Vec<_> = letters.take(scores.len()).collect();
            assert_eq!(packed.len(), scores.len().div_ceil(2), "{}", what());
            let scores = scores.to_vec();
            seen += 1;
            edited += usize::from(calls.iter().any(|call| matches!(call, Qualities(_))));
            assert_eq!(record.getReadBases(), Some(bases.as_slice()), "{}", what());
            assert_eq!(
                record.getBaseQualities(),
                Some(scores.as_slice()),
                "{}",
                what()
            );
        }
    }
    let counts = [seen, edited, refused];
    assert!(counts.iter().all(|&n| n > 200), "{counts:?}");
}

/// A BAM file with these frames, in members that end at any byte.
pub(super) fn bam(random: &mut Random, header: &SAMFileHeader, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut text = String::from("@HD\tVN:1.6\tSO:unsorted\n");
    let mut references = Vec::new();
    for (name, length) in REFERENCES {
        text += &format!("@SQ\tSN:{name}\tLN:{length}\n");
        references.extend((name.len() as i32 + 1).to_le_bytes());
        references.extend([name.as_bytes(), b"\0"].concat());
        references.extend(length.to_le_bytes());
    }
    for group in header.getReadGroups() {
        text += &format!("@RG\tID:{}\tSM:sample\n", group.getReadGroupId().unwrap());
    }
    let mut out = Vec::new();
    let mut stream = BlockCompressedOutputStream::new(&mut out, None).unwrap();
    stream.write(b"BAM\x01").unwrap();
    stream.write(&(text.len() as i32).to_le_bytes()).unwrap();
    stream.write(text.as_bytes()).unwrap();
    stream
        .write(&(REFERENCES.len() as i32).to_le_bytes())
        .unwrap();
    stream.write(&references).unwrap();
    for frame in frames {
        let (first, rest) = frame.split_at(random.below(frame.len()));
        stream.write(first).unwrap();
        if random.one_in(5) {
            stream.flush().unwrap();
        }
        stream.write(rest).unwrap();
    }
    stream.close().unwrap();
    drop(stream);
    out
}

/// What the entry says about a record that is returned in the short form.
fn is_ordinary_read_end(frame: &Frame) -> bool {
    let flags = i32::from(frame.flags);
    let mut rest = frame.tags.as_slice();
    let mut keys = Vec::new();
    while let Some((&[a, b, kind], value)) = rest.split_first_chunk() {
        let size = match kind {
            b'Z' => value.iter().position(|&b| b == 0).unwrap() + 1,
            b'A' | b'c' | b'C' => 1,
            b's' | b'S' => 2,
            b'i' | b'I' | b'f' => 4,
            _ => return false,
        };
        if [a, b] == *b"RG" {
            let known = [&b"Za\0"[..], b"Zgroup\0", b"Zgroup2\0"];
            if !known.contains(&&rest[2..3 + size]) {
                return false;
            }
        }
        if [a, b] == *b"PG" && !(kind == b'Z' && value[..size].is_ascii()) {
            return false;
        }
        keys.push([a, b]);
        rest = &value[size..];
    }
    let count = keys.len();
    keys.sort_unstable();
    keys.dedup();
    let has = |key: &[u8; 2]| keys.contains(key);
    flags & (1 | 4 | 8 | 256 | 512 | 2048) == 1
        && (flags & 64 != 0) != (flags & 128 != 0)
        && (0..4).contains(&frame.reference)
        && frame.mate == frame.reference
        && !frame.name.is_empty()
        && frame.name.iter().all(|b| (1..128).contains(b))
        && frame.length > 0
        && frame.cigar == [(frame.length as u32) << 4]
        && frame.quals[0] != 255
        && (count == keys.len() && count <= 16)
        && (has(b"RG") && !has(b"CG"))
}

#[test]
fn read_ends_without_a_record_are_those_of_the_record() {
    let header = header();
    let mut random = Random::new(7);
    let (mut short, mut full, mut failed, mut programs) = (0, 0, 0, [0; 3]);
    // Under STRICT, LENIENT and SILENT: full records that keep their encoded form, and others
    let mut encoded = [[0; 2]; 3];
    for round in 0..rounds(400) {
        let policy = [SILENT, LENIENT, SILENT, STRICT][round % 4];
        let mut frames = Vec::new();
        for _ in 0..random.below(30) {
            let style = random.pick(&[Style::Simple, Style::Simple, Style::Usual, Style::Any]);
            let mut frame = random.frame(style);
            if policy != SILENT && !random.one_in(40) {
                // The validation has nothing against these numbers.
                (frame.reference, frame.mapq) = (0, 60);
                (frame.start, frame.mate_start) = (99, 299);
                frame.insert = 300;
            }
            if !random.one_in(if policy == STRICT { 60 } else { 4 }) {
                // Most frames could be short but for one property.
                frame.cigar = vec![(frame.length as u32) << 4];
                frame.mate = frame.reference;
                let flags = [65, 129, 81, 145, 99, 147, 1089, 2113, 577, 73, 193];
                frame.flags = random.pick(&flags);
                let list = List::read(&frame.tags);
                if let (Some(mut list), true) = (list, style != Style::Any) {
                    let groups = ["a", "group", "group2", "group", "absent"];
                    let known = if policy == STRICT { 4 } else { 5 };
                    let group = random.pick(&groups[..known]);
                    list.insert(number(*b"RG"), Item::Text(group.into()));
                    match random.below(8) {
                        0 => {}
                        1 => {
                            list.insert(number(*b"PG"), Item::Text(Vec::new()));
                        }
                        2 | 3 => {
                            let program = random.pick(&["bwa", "bwa", "MarkDuplicates", "b\u{e9}"]);
                            list.insert(number(*b"PG"), Item::Text(program.into()));
                        }
                        _ => list.remove(number(*b"PG")),
                    }
                    frame.tags = list.write();
                    if random.one_in(6) {
                        // HTSJDK takes the last of two tags with one key.
                        let key = random.pick(&[b"RG", b"NM", b"PG"]);
                        let value = random.pick(&[&b"Za\0"[..], b"Aa", b"i\0\0\0\0"]);
                        let again = [key.as_slice(), value].concat();
                        frame.tags.extend(again);
                    }
                }
            }
            frames.push(frame);
        }
        let mut bytes: Vec<_> = frames.iter().map(Frame::bytes).collect();
        let damaged = random.below(3 * bytes.len() + 1);
        if let Some(bytes) = bytes.get_mut(damaged) {
            random.damage(bytes);
        }
        let mut file = bam(&mut random, &header, &bytes);
        if random.one_in(10) {
            file.truncate(file.len() - random.below(file.len() / 3));
        }
        let open = |packed: bool| {
            let mut factory = SamReaderFactory::make();
            factory.setValidationStringency(policy);
            factory.enable([SamReaderFactoryOption::EAGERLY_DECODE]);
            let input = SamInputResource::ofInputStream(Cursor::new(file.clone()));
            let mut reader = factory.openResource(input).ok()?;
            if packed {
                reader.prepare_packed_bam_scan(0);
            }
            Some(reader)
        };
        let (Some(mut packed), Some(mut eager)) = (open(true), open(false)) else {
            continue;
        };
        // Each reader writes the messages for the first record when it is asked for an iterator.
        let (packed, messages) = printed(|| packed.iterator());
        let (eager, expected) = printed(|| eager.iterator());
        assert_eq!(messages, expected);
        let (mut ends, mut records) = match (packed, eager) {
            (Ok(packed), Ok(eager)) => (packed.into_read_ends(true), eager),
            (packed, eager) => {
                let errors = [packed.err(), eager.err()].map(|e| e.map(|e| e.to_string()));
                assert_eq!(errors[0], errors[1]);
                continue;
            }
        };
        for i in 0.. {
            assert_eq!(ends.hasNext(), records.hasNext());
            let what = || format!("{i} {:?}\n{:?}", frames.get(i), bytes.get(i));
            let (end, messages) = printed(|| ends.next());
            let (record, expected) = printed(|| records.next());
            assert_eq!(messages, expected, "{}", what());
            let (end, record) = match (end, record) {
                (None, None) => break,
                (Some(Ok(end)), Some(Ok(record))) => (end, record),
                (end, record) => {
                    // Both fail at the same call, since both have read one record ahead.
                    let [end, record] = [end.map(|r| r.err()), record.map(|r| r.err())];
                    let tell =
                        |e: Option<Option<SamReaderError>>| e.map(|e| e.map(|e| e.to_string()));
                    assert_eq!(tell(end), tell(record), "{}", what());
                    failed += 1;
                    break;
                }
            };
            let end = match end {
                ReadEndInput::Full(other) => {
                    full += 1;
                    let decoded = other.getVariableBinaryRepresentation().is_none();
                    encoded[policy as usize][usize::from(decoded)] += 1;
                    assert!(record.getVariableBinaryRepresentation().is_none());
                    let (same, messages) = printed(|| fields(&other) == fields(&record));
                    assert!(same && messages.is_empty(), "{messages} {}", what());
                    continue;
                }
                ReadEndInput::Compact(end) => end,
            };
            assert_eq!(policy, SILENT);
            short += 1;
            if i != damaged {
                assert!(is_ordinary_read_end(&frames[i]), "{}", what());
            }
            let reverse = record.getReadNegativeStrandFlag();
            let five = if reverse {
                SAMRecord::getUnclippedEnd
            } else {
                SAMRecord::getUnclippedStart
            };
            let group = record
                .getReadGroup()
                .unwrap()
                .unwrap()
                .getReadGroupId()
                .unwrap();
            let strategy = ScoringStrategy::SUM_OF_BASE_QUALITIES;
            let score = DuplicateScoringStrategy::computeDuplicateScore(&record, strategy);
            assert_eq!(
                (
                    end.reference,
                    end.alignment_start,
                    end.coordinate,
                    end.reverse,
                    end.first,
                    end.score
                ),
                (
                    record.getReferenceIndex().unwrap(),
                    record.getAlignmentStart(),
                    five(&record).unwrap(),
                    reverse,
                    record.getFirstOfPairFlag().unwrap(),
                    score.unwrap(),
                ),
                "{}",
                what()
            );
            let (key_group, name) = end.key.split_at(end.group_len);
            assert_eq!(
                (key_group, Some(name)),
                (group, record.getReadName()),
                "{}",
                what()
            );
            // For the record itself no condition of the short form fails.
            assert!(record.getReadPairedFlag() && !record.getReadUnmappedFlag());
            assert!(!record.getMateUnmappedFlag().unwrap());
            assert!(!record.isSecondaryOrSupplementary());
            assert_eq!(record.getMateReferenceIndex().unwrap(), end.reference);
            let program = record.getStringAttribute("PG").unwrap();
            assert_eq!(end.program.as_deref(), program, "{}", what());
            programs[program.map_or(0, |id| 1 + usize::from(!id.is_empty()))] += 1;
        }
    }
    let counts = [short, full, failed];
    assert!(short > 200 && full > 500 && failed > 10, "{counts:?}");
    // Without the tag, with an empty one, with a name
    assert!(programs.iter().all(|&n| n > 20), "{programs:?}");
    let enough = encoded.iter().all(|[kept, _]| *kept > 100);
    assert!(enough, "{encoded:?}");
}

/// What `readTags` makes of a block: the list, or the exception that the first look-up throws.
/// Later look-ups find no tag then.
fn list_of(bytes: &[u8]) -> Result<List, String> {
    let list = BinaryTagCodec::readTags(bytes, 0, bytes.len() as i32, SILENT);
    let model = List::read(bytes);
    match list {
        Err(e) => {
            assert!(model.is_none(), "{e} {bytes:?}");
            Err(format!("{}: {:?}", e.className(), e.getMessage()))
        }
        Ok(list) => {
            let model = model.unwrap_or_else(|| panic!("{bytes:?}"));
            let nodes: Vec<_> = list.iter().flat_map(|head| head.iter()).collect();
            assert_eq!(nodes.len(), model.entries().count(), "{bytes:?}");
            for (node, (key, item)) in nodes.into_iter().zip(model.entries()) {
                assert_eq!(node.tag(), key, "{bytes:?}");
                assert!(
                    is_value(item, node.value(), node.isUnsignedArray()),
                    "{bytes:?}"
                );
            }
            Ok(model)
        }
    }
}

/// The value that HTSJDK's decoder makes. It gives integers as Integer, if they fit.
fn is_value(item: &Item, value: &SAMTagValue, unsigned: bool) -> bool {
    match (item, value) {
        (Item::Text(text), SAMTagValue::String(value)) => value
            .chars()
            .map(u32::from)
            .eq(text.iter().map(|&b| u32::from(b))),
        (Item::Char(c), SAMTagValue::Character(value)) => *value == *c as i8 as u16,
        (Item::Int(n), SAMTagValue::Integer(value)) => *n == i64::from(*value),
        (Item::Int(n), SAMTagValue::Long(value)) => n == value && *n > i64::from(i32::MAX),
        (Item::Float(bytes), SAMTagValue::Float(value)) => *bytes == value.to_le_bytes(),
        (Item::Array(kind, bytes), value) => {
            let (letter, content): (u8, Vec<u8>) = match value {
                SAMTagValue::ByteArray(a) => (b'c', a.toVec()),
                SAMTagValue::ShortArray(a) => (
                    b's',
                    a.toVec().iter().flat_map(|n| n.to_le_bytes()).collect(),
                ),
                SAMTagValue::IntArray(a) => (
                    b'i',
                    a.toVec().iter().flat_map(|n| n.to_le_bytes()).collect(),
                ),
                SAMTagValue::FloatArray(a) => (
                    b'f',
                    a.toVec().iter().flat_map(|n| n.to_le_bytes()).collect(),
                ),
                _ => return false,
            };
            kind.to_ascii_lowercase() == letter
                && (kind.is_ascii_uppercase() == unsigned)
                && *bytes == content
        }
        _ => false,
    }
}

/// `isValid` and the getters of one attribute, before the list of all attributes exists.
#[test]
fn single_tags_are_looked_up_like_in_the_list() {
    let header = header();
    let mut random = Random::new(8);
    let (mut hits, mut misses, mut damaged, mut long) = (0, 0, 0, 0);
    for _ in 0..rounds(2000) {
        let style = random.style();
        let mut frame = random.frame(style);
        // Without CG no look-up touches the CIGAR.
        frame.tags = loop {
            let mut tags = random.tags(style);
            if random.one_in(4) && !tags.is_empty() {
                let at = random.below(tags.len());
                if random.one_in(2) {
                    tags.truncate(at);
                } else {
                    tags[at] ^= 1 << random.below(8);
                }
            }
            if !tags.windows(2).any(|pair| pair == b"CG") {
                break tags;
            }
        };
        let policy = random.pick(&[SILENT, LENIENT, STRICT]);
        let list = list_of(&frame.tags);
        long += usize::from(frame.tags.len() > 65_535);
        let mut lazy = decode(&frame.bytes(), &header, policy);
        let mut expected = list.clone();
        if random.one_in(2) {
            // The validation looks for the read group and casts it.
            let first = random.one_in(2);
            let result = tell_errors(SAMRecord::validateFields(&mut lazy, first));
            let record = decode(&frame.bytes(), &header, policy);
            let mut record = &record.intoReaderRecord().unwrap();
            assert_eq!(
                result,
                tell_errors(SAMRecord::validateFields(&mut record, first))
            );
            let mut other = frame.clone();
            other.tags = Vec::new();
            let mut other = decode(&other.bytes(), &header, policy);
            let other = tell_errors(SAMRecord::validateFields(&mut other, first));
            // An earlier error can end the validation before it asks for the tags.
            let ended = first && result == other;
            match &list {
                Err(e) if !ended => {
                    assert_eq!(result.as_ref(), Err(e), "{frame:?}");
                    expected = Ok(List::default());
                }
                Ok(list) if !ended => match list.find(number(*b"RG")) {
                    None => assert_eq!(result, other, "{frame:?}"),
                    Some(Item::Text(group)) => {
                        let group: String = group.iter().map(|&b| char::from(b)).collect();
                        let known = header.getReadGroup(group.as_str()).is_some();
                        let message = format!("RG ID on SAMRecord not found in header: {group}");
                        match &result {
                            Ok(told) => assert_eq!(told.contains(&message), !known, "{frame:?}"),
                            // A CIGAR that is not valid, with STRICT
                            Err(_) => assert_eq!(result, other, "{frame:?}"),
                        }
                    }
                    Some(_) => assert!(result.unwrap_err().contains("ClassCast"), "{frame:?}"),
                },
                _ => (),
            }
            if ended {
                // It is not known whether the tags were read.
                continue;
            }
        }
        let fast = if random.one_in(2) {
            lazy.clone().intoReaderRecord().unwrap()
        } else {
            let mut fast = lazy.clone().intoReaderRecord().unwrap();
            fast.setValidationStringency(random.pick(&[SILENT, LENIENT, STRICT]));
            fast
        };
        for _ in 0..1 + random.below(5) {
            let key = number(random.key());
            let what = || format!("{key} {policy:?} {frame:?}");
            if random.one_in(2) {
                let present = [
                    fast.hasAttribute(key).map_err(|e| e.tell()),
                    lazy.hasAttribute(key).map_err(|e| e.tell()),
                ];
                let known = expected.as_ref().map(|list| list.find(key).is_some());
                let known = known.map_err(Clone::clone);
                assert_eq!(present, [known.clone(), known], "{}", what());
                if expected.is_err() {
                    damaged += 1;
                    expected = Ok(List::default());
                }
            }
            let values = [
                fast.getAttribute(key).map_err(|e| e.tell()),
                lazy.getAttribute(key).map_err(|e| e.tell()),
            ];
            match &expected {
                Err(e) => {
                    damaged += 1;
                    assert_eq!(values, [Err(e.clone()), Err(e.clone())], "{}", what());
                    expected = Ok(List::default());
                }
                Ok(list) => {
                    let values = values.map(Result::unwrap);
                    match list.find(key) {
                        None => {
                            misses += 1;
                            assert_eq!(values, [None, None], "{}", what());
                        }
                        Some(item) => {
                            hits += 1;
                            let unsigned =
                                matches!(item, Item::Array(k, _) if k.is_ascii_uppercase());
                            for value in values {
                                assert!(is_value(item, value.unwrap(), unsigned), "{}", what());
                            }
                            // The attributes count as read.
                            assert_eq!(fast.isUnsignedArrayAttribute(key).unwrap(), unsigned);
                            let text = fast.getStringAttribute(key);
                            assert_eq!(text.is_ok(), matches!(item, Item::Text(_)), "{}", what());
                            let number = fast.getIntegerAttribute(key);
                            if let Item::Int(n) = item {
                                let fits = i32::try_from(*n).ok();
                                assert_eq!(number.ok().flatten(), fits, "{}", what());
                            }
                        }
                    }
                }
            }
        }
        if fast.getValidationStringency() == SILENT {
            // Look-ups leave the encoded form as it was, also a damaged one.
            let mut model = Model::new(&Frame {
                tags: Vec::new(),
                ..frame.clone()
            })
            .unwrap();
            model.block = Some(frame.variable());
            assert_eq!(output(&fast).ok(), model.encode(), "{frame:?}");
        }
    }
    let counts = [hits, misses, damaged];
    assert!(
        counts.iter().all(|&n| n > 60) && long > 0,
        "{counts:?} {long}"
    );
}

fn tell_errors<E: Failure>(
    result: Result<Option<Vec<SAMValidationError>>, E>,
) -> Result<String, String> {
    let errors = result.map_err(|e| e.tell())?;
    let errors = errors.iter().flatten().map(|e| e.to_string());
    Ok(errors.collect::<Vec<_>>().join("\n"))
}

#[test]
fn metric_batches_keep_bam_lookahead() {
    let path = std::env::temp_dir().join(format!("bam-batches-{}.bam", std::process::id()));
    let mut random = Random::new(717);
    let header = header();
    let mut batched = 0;
    for damaged in 0..=32 {
        let frames = (0..32)
            .map(|i| {
                let mut frame = random.frame(Style::Simple);
                frame.name = format!("read{i}").into_bytes();
                frame.reference = if i == damaged { 99 } else { 0 };
                frame.start = i;
                frame.mapq = 20;
                let mate = random.pick(&[(0, -1, -1), (65, 0, 5), (65, 1, 5)]);
                (frame.flags, frame.mate, frame.mate_start) = mate;
                frame.insert = 0;
                frame.cigar = vec![(frame.length as u32) << 4];
                frame.quals.fill(25);
                frame.tags = b"ZZZtext\0".to_vec();
                frame.bytes()
            })
            .collect::<Vec<_>>();
        std::fs::write(&path, bam(&mut random, &header, &frames)).unwrap();
        for policy in [STRICT, SILENT] {
            let mut scan = |limit| {
                let mut rows = Vec::new();
                let mut accept = |r: &SAMRecord| -> Result<(), SamReaderError> {
                    rows.push((
                        r.getAlignmentStart(),
                        r.getReadBases().unwrap().to_vec(),
                        r.getReferenceName().to_owned(),
                        r.getMateReferenceName().to_owned(),
                        [r.getReferenceIndex(), r.getMateReferenceIndex()].map(Result::unwrap),
                        r.getHeader().unwrap().getSequenceDictionary().size(),
                    ));
                    Ok(())
                };
                let mut factory = SamReaderFactory::make();
                factory.setValidationStringency(policy);
                let mut reader = factory.open(&path).unwrap();
                let mut read = || -> Result<(), SamReaderError> {
                    let mut it = reader.iterator()?;
                    loop {
                        if let Some(batch) = it.take_batch(0, limit) {
                            batched += batch.count();
                            // What becomes of a record is nothing to the next one.
                            let mut others = 0;
                            let (result, messages) = batch.visit_mut(|r| {
                                accept(r)?;
                                others += 1;
                                match others % 5 {
                                    1 => r.setHeader(Arc::new(SAMFileHeader::new())).unwrap(),
                                    2 => r.setHeader(None).unwrap(),
                                    3 => r.setReferenceIndex(1).unwrap(),
                                    _ => {}
                                }
                                Ok::<_, SamReaderError>(())
                            });
                            assert!(messages.is_empty());
                            result?;
                        } else if let Some(next) = it.next() {
                            accept(&next?)?;
                        } else {
                            return Ok(());
                        }
                    }
                };
                let result = read().map_err(|e| e.to_string());
                (rows, result)
            };
            let expected = scan(0);
            for limit in [1, 3, 17, 64] {
                assert_eq!(scan(limit), expected, "{damaged} {limit}");
            }
        }
    }
    assert!(batched > 1000, "{batched}");
    std::fs::remove_file(path).unwrap();
}
