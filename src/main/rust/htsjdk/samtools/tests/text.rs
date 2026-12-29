//! The text of a record: EQH-RECORD-TEXT.
use super::encoded_records::{decode, Failure};
use super::frames::{header, number, Style};
use crate::htsjdk::samtools::util::AsciiWriter;
use crate::htsjdk::samtools::{
    SAMRecord, SAMRecordError, SAMTag, SAMTagValue as Value, SAMTextWriter, SAMWriterError,
    SamFlagField, TextTagCodec, ValidationStringency,
};
use crate::testing::{rounds, Random};
use std::{cell::RefCell, io, rc::Rc};

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `TextTagCodec.encode` and `encodeUnsignedArray`. With `text`, half of a surrogate pair is an
/// error, because a `String` cannot have it.
fn tag(name: &str, value: &Value, unsigned: bool, text: bool) -> Result<Vec<u16>, String> {
    fn array<T: Copy, N: ToString>(kind: char, values: &[T], number: impl Fn(T) -> N) -> String {
        let numbers = values
            .iter()
            .map(|&x| format!(",{}", number(x).to_string()));
        format!("B:{kind}{}", numbers.collect::<String>())
    }
    let shown = match value {
        Value::String(s) => format!("Z:{s}"),
        Value::Character(c) if text && char::from_u32((*c).into()).is_none() => {
            return Err("Unpaired UTF-16 code unit in character tag".into());
        }
        Value::Character(c) => return Ok([units(name), units(":A:"), vec![*c]].concat()),
        Value::Float(x) => format!("f:{}", java_float(*x)),
        Value::ByteArray(a) if unsigned => a.read(|a| array('C', a, |x| x)),
        Value::ByteArray(a) => a.read(|a| array('c', a, |x| x as i8)),
        Value::ShortArray(a) if unsigned => a.read(|a| array('S', a, |x| x as u16)),
        Value::ShortArray(a) => a.read(|a| array('s', a, |x| x)),
        Value::IntArray(a) if unsigned => a.read(|a| array('I', a, |x| x as u32)),
        Value::IntArray(a) => a.read(|a| array('i', a, |x| x)),
        Value::FloatArray(_) if unsigned => {
            return Err("Unrecognized unsigned array type float".into());
        }
        Value::FloatArray(a) => a.read(|a| array('f', a, java_float)),
        number => format!("i:{}", number.asInteger().expect("a number")),
    };
    Ok(units(&format!("{name}:{shown}")))
}

fn java_float(x: f32) -> String {
    let mut text = String::new();
    java_behavior::decimal::float_to_string(x, &mut text);
    text
}

/// What `SAMTextWriter.writeAlignment` passes to its writer, in the order of the calls, up to
/// the field that fails. With a text for `null` it is `SAMRecord.getSAMString`.
fn fields(
    r: &SAMRecord,
    flags: SamFlagField,
    null: Option<&str>,
) -> (Vec<Vec<u16>>, Result<(), String>) {
    let mut done = Vec::new();
    let absent = || {
        let message = "Cannot invoke \"String.length()\" because \"str\" is null";
        SAMRecordError::NullPointer(message.into()).tell()
    };
    let result = (|| {
        let mut put = |field: Vec<u16>| {
            done.push(field);
            done.push(units("\t"));
        };
        let name = r.tryGetReadName().map_err(|e| e.tell())?;
        put(units(name.or(null).ok_or_else(absent)?));
        let flags = flags.format(r.getFlags());
        put(units(&flags.map_err(|e| {
            format!("{}: {:?}", e.className(), e.getMessage())
        })?));
        put(units(r.getReferenceName()));
        put(units(&r.getAlignmentStart().to_string()));
        put(units(&r.getMappingQuality().to_string()));
        let cigar = r.tryGetCigarString().map_err(|e| e.tell())?;
        put(units(cigar.or(null).ok_or_else(absent)?));
        let mate = r.getMateReferenceName();
        let same = mate == r.getReferenceName() && mate != "*";
        put(units(if same { "=" } else { mate }));
        put(units(&r.getMateAlignmentStart().to_string()));
        put(units(&r.getInferredInsertSize().to_string()));
        put(units(&r.getReadString().map_err(|e| e.tell())?));
        let scores = r.getBaseQualityString().map_err(|e| e.tell())?;
        put(units(scores.as_deref().or(null).ok_or_else(absent)?));
        // The tab stands before a tag and is there only if the list can be read.
        let head = r.tryGetBinaryAttributes();
        done.pop();
        let head = head.map_err(|e| e.tell())?;
        for node in head.into_iter().flat_map(|head| head.iter()) {
            done.push(units("\t"));
            let name = SAMTag::makeStringTag(node.tag());
            let name = name.map_err(|e| SAMRecordError::Index(e).tell())?;
            let text = tag(name, node.value(), node.isUnsignedArray(), null.is_some());
            done.push(text.map_err(|e| SAMRecordError::IllegalArgument(e).tell())?);
        }
        Ok(())
    })();
    if result.is_ok() && null.is_none() {
        done.push(units("\n"));
    }
    (done, result)
}

/// A record that has come from a file, or one that a program has made out of it.
fn record(random: &mut Random, long: usize) -> SAMRecord {
    let style = random.style();
    let frame = random.frame(style);
    let policy = random.pick(&[ValidationStringency::SILENT, ValidationStringency::STRICT]);
    let mut frame = frame.bytes();
    if random.one_in(12) {
        random.damage(&mut frame);
    }
    let header = header();
    let codec = crate::htsjdk::samtools::BAMRecordCodec::new(header.clone());
    let mut record = match codec.decodeFrom(frame.as_slice()) {
        Ok(Some(_)) => decode(&frame, &header, policy).intoReaderRecord(),
        _ => Ok(SAMRecord::new(Some(header))),
    }
    .unwrap_or_default();
    if random.one_in(3) {
        let _ = record.getAttributes();
    }
    if random.one_in(long) {
        let text = "long ".repeat(random.below(40_000));
        let _ = record.setAttribute("XL", Value::String(text));
    }
    while random.one_in(4) {
        match random.below(9) {
            0 => record.setReadName(random.pick(&[None, Some(""), Some("n\u{e9}\u{1f600}")])),
            1 => {
                record.setCigarString(random.pick(&[None, Some("*"), Some("3S7M2I1D2147483647N")]))
            }
            2 => record.setReadBasesArray(random.many(9, |r| r.next() as u8)),
            3 => record.setReadBasesArray(None),
            4 => record.setBaseQualitiesArray(random.many(9, |r| r.below(97) as u8)),
            5 => record.setBaseQualitiesArray(None),
            6 => {
                let c = random.pick(&[65, 0xe9, 0x416, 0xd800, 0xdfff, 0xffff]);
                let _ = record.setAttribute("XC", Value::Character(c));
            }
            7 => {
                let _ = record.setAttribute("XZ", Value::String("\u{e9} \u{1f600}".into()));
            }
            _ => {
                record.setInferredInsertSize(random.pick(&[i32::MIN, -1, i32::MAX]));
                record.setAlignmentStart(random.int() as i32);
            }
        }
    }
    record
}

#[test]
fn the_text_of_a_record_has_the_fields_of_java() {
    let mut random = Random::new(1);
    let mut counts = [0; 3];
    for round in 0..rounds(40_000) {
        let record = record(&mut random, 500);
        let (done, end) = fields(&record.clone(), SamFlagField::DECIMAL, Some("null"));
        let done = String::from_utf16(&done.concat()).unwrap();
        // The model has decoded its own clone, so this one can still have packed tags.
        let mut line = b"before ".to_vec();
        let found = record.clone().appendSAMString(&mut line);
        assert_eq!(found.map_err(|e| e.tell()), end, "round {round}");
        assert_eq!(String::from_utf8(line).unwrap(), format!("before {done}"));
        let whole = record.getSAMString().map_err(|e| e.tell());
        counts[0] += usize::from(whole.is_ok());
        counts[1] += usize::from(whole.is_err());
        counts[2] += usize::from(!done.is_ascii());
        assert_eq!(whole, end.map(|()| done), "round {round}");
    }
    assert!(counts.iter().all(|&n| n > 300), "{counts:?}");
}

/// `BinaryTagCodec.readTags` takes F as the type of an array, and the text codec does not.
#[test]
fn an_unsigned_array_of_floats_has_no_text() {
    let mut frame = Random::new(4).frame(Style::Simple);
    for (kind, expected) in [
        (b'f', Ok("\tXF:B:f,1.5")),
        (
            b'F',
            Err("java.lang.IllegalArgumentException: Some(\"Unrecognized unsigned array type float\")"),
        ),
    ] {
        let one = 1i32.to_le_bytes();
        frame.tags = [b"XFB", &[kind][..], &one, &1.5f32.to_le_bytes()].concat();
        let record = decode(&frame.bytes(), &header(), ValidationStringency::STRICT);
        let record = record.intoReaderRecord().unwrap();
        let (done, end) = fields(&record.clone(), SamFlagField::DECIMAL, Some("null"));
        let found = record.getSAMString().map_err(|e| e.tell());
        assert_eq!(
            found,
            end.map(|()| String::from_utf16(&done.concat()).unwrap())
        );
        match expected {
            Ok(tag) => assert!(found.unwrap().ends_with(tag)),
            Err(error) => assert_eq!(found.unwrap_err(), error),
        }
    }
}

/// Accepts a number of bytes, a part of them in each call.
#[derive(Clone)]
struct Sink {
    calls: Rc<RefCell<Vec<Vec<u8>>>>,
    left: usize,
    part: usize,
}
impl io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(self.left).min(self.part);
        self.calls.borrow_mut().push(bytes[..n].to_vec());
        self.left -= n;
        if n == 0 {
            // The next attempt can succeed.
            self.left = 1000;
            return Err(io::Error::other("full"));
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.calls.borrow_mut().push(Vec::new());
        Ok(())
    }
}

fn tell(error: SAMWriterError) -> String {
    match error {
        SAMWriterError::Record(e) => e.tell(),
        SAMWriterError::Flag(e) => format!("{}: {:?}", e.className(), e.getMessage()),
        e => e.to_string(),
    }
}

#[test]
fn a_text_writer_makes_the_calls_of_one_that_writes_each_field() {
    let mut random = Random::new(2);
    let mut counts = [0; 3];
    for round in 0..rounds(1500) {
        let sink = |left, part| Sink {
            calls: Rc::default(),
            left,
            part,
        };
        let left = random.pick(&[100, 131_072, 200_000, 262_144, usize::MAX]);
        let part = random.pick(&[50_000, 131_072, usize::MAX]);
        let sinks = [sink(left, part), sink(left, part)];
        let flags = random.pick(SamFlagField::values());
        let mut writer = SAMTextWriter::withFlagField(sinks[0].clone(), flags).unwrap();
        let mut model = AsciiWriter::new(sinks[1].clone());
        let (mut errors, mut total) = (0, 0);
        for _ in 0..random.below(60) {
            let mut record = record(&mut random, 8);
            let (mut done, end) = fields(&record.clone(), flags, None);
            let size = |fields: &[Vec<u16>]| fields.iter().map(Vec::len).sum::<usize>();
            if end.is_ok() && random.one_in(20) {
                // Its last byte fills the buffer, and then Java writes at once.
                let room = 131_072 - (total + size(&done)) % 131_072;
                let name = record.getReadName().expect("a line has a name");
                record.setReadName(format!("{name}{}", "n".repeat(room)).as_str());
                done = fields(&record.clone(), flags, None).0;
            }
            total += size(&done);
            let written = done.iter().try_for_each(|field| {
                let written = model.write(field, 0, field.len());
                written.map_err(|e| tell(e.into()))
            });
            let found = writer.writeAlignmentRef(&record).map_err(tell);
            assert_eq!(found, written.and(end), "round {round}");
            assert!(sinks[0].calls == sinks[1].calls, "round {round}");
            counts[0] += usize::from(found.is_ok());
            errors += usize::from(found.is_err());
            // Java's callers stop here. The rest shows what is left in the buffer.
            if errors > 1 {
                break;
            }
        }
        counts[1] += errors;
        if random.one_in(2) {
            let found = writer.getWriter().close().map_err(|e| e.to_string());
            counts[2] += usize::from(found.is_err());
            assert_eq!(found, model.close().map_err(|e| e.to_string()));
            // It stays open if its last bytes could not be written. If not, only a record
            // without a name has an error before that of the closed stream.
            for name in [None, Some("name")].into_iter().filter(|_| found.is_ok()) {
                let mut record = SAMRecord::new(Some(header()));
                record.setReadName(name);
                let written = name.map_or(Ok(()), |name| model.write(&units(name), 0, 4));
                let end = fields(&record, flags, None).1;
                let end = written.map_err(|e| tell(e.into())).and(end);
                assert!(end.is_err());
                assert_eq!(writer.writeAlignmentRef(&record).map_err(tell), end);
            }
        }
        drop((writer, model));
        assert!(sinks[0].calls == sinks[1].calls, "round {round}");
    }
    assert!(counts.iter().all(|&n| n > 100), "{counts:?}");
}

/// The tags that `ScalarTags` accepts, with unusual names and characters.
#[test]
fn packed_tags_have_the_text_of_the_list() {
    let mut random = Random::new(3);
    let mut texts = 0;
    for _ in 0..rounds(20_000) {
        let mut frame = random.frame(Style::Usual);
        frame.tags = random.tags(Style::Usual);
        if random.one_in(4) {
            let name = [random.next() as u8, random.next() as u8 & 0x7f];
            let value: &[u8] =
                random.pick(&[b"A\xe9", b"A\0", b"Z\0", b"C\xff", b"I\xff\xff\xff\xff"]);
            if number(name) != number(*b"CG") {
                frame.tags = [&name, value].concat();
            }
        }
        let record = decode(&frame.bytes(), &header(), ValidationStringency::SILENT);
        let packed = record.intoReaderRecord().unwrap();
        let listed = packed.clone();
        if listed.getAttributes().is_err() {
            // It is reported only once.
            continue;
        }
        texts += 1;
        assert_eq!(packed.getSAMString(), listed.getSAMString());
    }
    assert!(texts > 15_000, "{texts}");
}

/// `decode` of HTSJDK returns an unsigned array inside of a wrapper, for which `encode` has no type.
/// The parser of a line gives the array itself to the record.
#[test]
fn a_decoded_unsigned_array_is_encoded_only_as_one() {
    let codec = TextTagCodec::new();
    for text in ["XA:B:C,1,200", "XA:B:S,1,40000", "XA:B:I,1,4000000000"] {
        let tag = codec.decode(text).unwrap();
        assert!(tag.isUnsignedArray());
        for value in [tag.getValue().clone(), tag.getValue().deepCopy()] {
            assert_eq!(
                codec.encode("XA", &value).unwrap_err(),
                "When writing BAM, unrecognized tag type htsjdk.samtools.TagValueAndUnsignedArrayFlag"
            );
            assert_eq!(codec.encodeUnsignedArray("XA", &value).unwrap(), text);
        }
        let shared = tag.getValue().clone();
        let (key, flagged) = tag.intoParts();
        assert_eq!((key.as_str(), flagged.isUnsignedArray), ("XA", true));
        assert!(codec.encode("XA", &flagged.value).is_ok());
        assert!(codec.encode("XA", &shared).is_err());
        let (_, flagged) = codec.decode_for_record(text).unwrap();
        assert!(codec.encode("XA", &flagged.value).is_ok());
    }
    let signed = codec.decode("XA:B:c,1,-2").unwrap();
    assert_eq!(
        codec.encode("XA", signed.getValue()).unwrap(),
        "XA:B:c,1,-2"
    );
}

#[test]
fn simple_tags_of_a_line_are_those_of_the_decoder() {
    let codec = TextTagCodec::new();
    let (mut simple, mut other) = (0, 0);
    for key in ["XA", "a1", "1A", "X", "ABC", "Xé", "X_"] {
        for kind in ["i", "Z", "A", "f", "H", "B", "?"] {
            for value in [
                "",
                "0",
                "-0",
                "+7",
                "007",
                "2147483647",
                "2147483648",
                "4294967295",
                "-2147483649",
                "٣",
                " 1",
                "x:y",
                "é",
                "c,1",
            ] {
                let text = format!("{key}:{kind}:{value}");
                match codec.simple_record_tag(&text) {
                    Some((code, value)) => {
                        let tag = codec.decode(&text).expect("a tag");
                        assert_eq!(
                            number(*tag.getKey().as_bytes().first_chunk().unwrap()),
                            code
                        );
                        assert_eq!(tag.getKey().len(), 2, "{text}");
                        assert_eq!((tag.getValue(), tag.isUnsignedArray()), (&value, false));
                        simple += 1;
                    }
                    None => other += 1,
                }
            }
        }
    }
    assert!(simple > 30 && other > 100, "{simple} {other}");
}
