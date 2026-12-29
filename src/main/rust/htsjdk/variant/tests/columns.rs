//! Values and columns of a record: EQH-INFO-TEXT, EQH-INFO-BCF, EQH-INFO-ORDER and
//! EQH-VCF-COLUMNS.
use super::lines::{Header, INFO};
use crate::htsjdk::tribble::readers::PositionalBufferedStream;
use crate::htsjdk::variant::bcf2::BCF2Codec;
use crate::htsjdk::variant::variantcontext::writer::{
    IntGenotypeFieldAccessors, VariantContextWriter, VariantContextWriterBuilder,
};
use crate::htsjdk::variant::variantcontext::{
    Allele, Genotype, GenotypeBuilder, GenotypesContext, SharedVariantContext,
    VariantAttribute as Value, VariantAttributes, VariantContext, VariantContextBuilder,
};
use crate::htsjdk::variant::vcf::{
    VCFCodec, VCFEncoder, VCFHeader, VCFHeaderVersion, VCFPercentEncodedTextTransformer,
};
use crate::testing::{rounds, Random};
use java_behavior::hash_map::{JavaHashMap, JavaString};
use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub(super) fn codec(header: &Header) -> (VCFCodec, Arc<VCFHeader>) {
    let mut codec = VCFCodec::new();
    let version = match header.minor {
        1 => VCFHeaderVersion::VCF4_1,
        2 => VCFHeaderVersion::VCF4_2,
        _ => VCFHeaderVersion::VCF4_3,
    };
    let header = codec
        .parseHeaderFromLines(&header.lines[1..], version)
        .unwrap();
    (codec, header)
}

/// `String.compareTo`
fn by_utf16(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// The map that `AbstractVCFCodec.parseInfo` fills, in the order of the insertions.
type Map = Vec<(String, Value)>;

fn put(map: &mut Map, name: &str, value: Value) -> Option<Value> {
    match map.iter_mut().find(|(other, _)| other == name) {
        Some((_, old)) => Some(std::mem::replace(old, value)),
        None => {
            map.push((name.to_owned(), value));
            None
        }
    }
}

fn parse_info(text: &str, header: &Header) -> Result<Map, &'static str> {
    if text.is_empty() {
        return Err("requires a valid (non-zero length) info field");
    }
    let mut map = Map::new();
    if text == "." {
        return Ok(map);
    }
    if text.contains(['\t', ' ']) {
        return Err("does not allow for whitespace in the INFO field");
    }
    // The names that the header declares, and whether they are flags.
    let flag = |name: &str| {
        let line = format!("##INFO=<ID={name},");
        let line = header.lines.iter().find(|other| other.starts_with(&line))?;
        Some(line.contains(",Type=Flag,"))
    };
    let decode = |part: &str| match header.minor {
        3 => VCFPercentEncodedTextTransformer::decodePercentEncodedChars(part).into_owned(),
        _ => part.to_owned(),
    };
    for field in text.split(';') {
        let Some((name, value)) = field.split_once('=') else {
            let value = match flag(field) {
                Some(false) => Value::Missing,
                _ => Value::Boolean(true),
            };
            put(&mut map, field, value);
            continue;
        };
        let parts: Vec<_> = value.split(',').map(decode).collect();
        let value = match &*parts {
            [one] if one == "0" && flag(name) == Some(true) => continue,
            [one] if one.is_empty() => Value::Missing,
            [one] => Value::String(one.clone()),
            _ => Value::List(parts.into_iter().map(Value::String).collect()),
        };
        put(&mut map, name, value);
    }
    Ok(map)
}

/// Equal values, of which none or both are HTSJDK's constant for a missing value. The getters with
/// a default tell this constant from the text `.`, to which it is equal.
fn exact(value: &Value) -> (bool, &Value) {
    (matches!(value, Value::Missing), value)
}

/// A line with this INFO column
fn line(header: &Header, info: &str) -> String {
    let mut line = format!("1\t100\t.\tA\tC\t.\t.\t{info}");
    if !header.samples.is_empty() {
        line += "\tGT";
        line += &"\t0/1".repeat(header.samples.len());
    }
    line
}

#[test]
fn an_info_column_is_the_map_of_its_values() {
    let mut random = Random::new(1);
    let (mut errors, mut wide, mut read, mut missing, mut points) = (0, 0, 0, 0, 0);
    for round in 0..rounds(700) {
        let header = random.vcf_header();
        let (mut codec, vcf_header) = codec(&header);
        let info = random.info(false);
        let decoded = codec.decode(&line(&header, &info));
        let mut model = match parse_info(&info, &header) {
            Ok(model) => model,
            Err(message) => {
                if decoded.is_ok() && info.contains('\t') {
                    // The tab ends the column.
                    continue;
                }
                errors += 1;
                let error = decoded.unwrap_err();
                let told = error.getMessage().unwrap_or_default();
                assert!(
                    told.contains(message) || info.contains('\t'),
                    "{told} {info:?}"
                );
                continue;
            }
        };
        let end = model.iter().find(|(name, _)| name == "END");
        if end.is_some_and(|(_, value)| value.to_string().parse() != Ok(100)) {
            // The record needs a valid end.
            continue;
        }
        let record = decoded.unwrap().unwrap();
        wide += usize::from(model.len() > 32);
        let what = format!("{info:?} {:?}", header.lines);
        let mut map = record.getAttributes().clone();
        if round % 50 == 0 {
            // Several threads split the field and make the values.
            std::thread::scope(|scope| {
                for _ in 0..3 {
                    scope.spawn(|| {
                        for (name, value) in &model {
                            assert_eq!(map.get(name).map(exact), Some(exact(value)), "{what}");
                        }
                    });
                }
            });
        }
        let original = model.clone();
        let mut edited = false;
        for _ in 0..random.below(12) {
            let name = match random.pick(&[0, 0, 1]) {
                0 if !model.is_empty() => model[random.below(model.len())].0.clone(),
                _ => random.info_name().to_owned(),
            };
            let place = model.iter().position(|(other, _)| *other == name);
            let expected = place.map(|i| model[i].1.clone());
            match random.below(12) {
                0..=2 => {
                    read += 1;
                    let expected = expected.as_ref().map(exact);
                    assert_eq!(map.get(&name).map(exact), expected, "{name} {what}");
                    let number = record.getAttributeAsInt(&name, 7);
                    match original.iter().find(|(other, _)| *other == name) {
                        None | Some((_, Value::Missing)) => {
                            assert_eq!(number.unwrap(), 7, "{name} {what}");
                            missing += 1;
                        }
                        Some((_, Value::String(text))) if text == "." => {
                            assert!(number.is_err(), "{name} {what}");
                            points += 1;
                        }
                        _ => (),
                    }
                }
                3 => assert_eq!(map.contains_key(&name), place.is_some(), "{name} {what}"),
                4 => assert_eq!(map.len(), model.len(), "{what}"),
                5 => assert!(map.keys().eq(model.iter().map(|(name, _)| name)), "{what}"),
                6 => assert!(
                    map.values()
                        .map(exact)
                        .eq(model.iter().map(|(_, value)| exact(value))),
                    "{what}"
                ),
                7 | 8 => {
                    edited = true;
                    let value = Value::Integer(random.below(100) as i32);
                    let old = map.insert(name.clone(), value.clone());
                    assert_eq!(old, put(&mut model, &name, value), "{name} {what}");
                }
                9 => {
                    edited = true;
                    assert_eq!(map.remove(&name), expected, "{name} {what}");
                    place.map(|i| model.remove(i));
                }
                10 => {
                    // An edit of a copy leaves the first map as it is.
                    let copy = map.clone();
                    map.insert("copy".into(), Value::Null);
                    map = copy;
                }
                _ => map = record.getAttributes().clone().into_iter_of(edited, &map),
            }
        }
        let pairs: Map = map
            .iter()
            .map(|(name, value)| (name.to_owned(), value.clone()))
            .collect();
        assert_eq!(pairs, model, "{what}");
        let values = [&pairs, &model].map(|map| map.iter().map(|pair| exact(&pair.1).0));
        let [a, b] = values;
        assert!(a.eq(b), "{what}");
        assert_eq!(
            map,
            model.iter().cloned().collect::<VariantAttributes>(),
            "{what}"
        );
        assert_eq!(map.is_empty(), model.is_empty());

        // The record itself has not changed, and the encoder writes its values.
        let mut fields: Vec<_> = original
            .iter()
            .map(|(name, value)| (name, VCFEncoder::formatVCFField(value).unwrap().unwrap()))
            .collect();
        fields.sort_by(|a, b| by_utf16(a.0, b.0));
        let bare = |name: &str| {
            let line = vcf_header.getInfoHeaderLine(name);
            line.is_some_and(|line| line.isFixedCount() && line.getCount().unwrap() == 0)
        };
        let fields: Vec<_> = fields
            .into_iter()
            .map(|(name, text)| match text.is_empty() || bare(name) {
                true => name.clone(),
                false => format!("{name}={text}"),
            })
            .collect();
        let column = if fields.is_empty() {
            ".".to_owned()
        } else {
            fields.join(";")
        };
        let encoder = VCFEncoder::new(Arc::clone(&vcf_header), true, false);
        assert_eq!(
            encoder.encode(&record).unwrap(),
            line(&header, &column),
            "{what}"
        );
    }
    assert!(
        errors > 5 && wide > 4 && read > 300 && missing > 50 && points > 5,
        "{errors} {wide} {read} {missing} {points}"
    );
}

trait Refresh {
    fn into_iter_of(self, edited: bool, other: &Self) -> Self;
}
impl Refresh for VariantAttributes {
    /// The unsplit map of the record in place of one that was only read
    fn into_iter_of(self, edited: bool, other: &Self) -> Self {
        if edited {
            other.clone()
        } else {
            self
        }
    }
}

/// The same record with values that are not text any more.
fn with_values(record: &VariantContext) -> VariantContext {
    let mut builder = VariantContextBuilder::fromVariant(record);
    for (name, value) in record.getAttributes() {
        builder.attribute(name, value.clone());
    }
    builder.make().unwrap()
}

/// Read some values, which must not matter.
fn look(random: &mut Random, record: &VariantContext) {
    for _ in 0..random.below(4) {
        record.getAttributes().get(random.info_name());
    }
}

#[derive(Clone, Default)]
pub(super) struct Bytes(pub(super) Arc<Mutex<Vec<u8>>>);
impl Write for Bytes {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn bcf(header: &VCFHeader, record: &VariantContext) -> (Vec<u8>, Result<(), String>) {
    bcf_file(header, std::slice::from_ref(record))
}

fn bcf_file(header: &VCFHeader, records: &[VariantContext]) -> (Vec<u8>, Result<(), String>) {
    let bytes = Bytes::default();
    let mut builder = VariantContextWriterBuilder::new();
    builder.clearOptions();
    builder.setReferenceDictionary(header.getSequenceDictionary().unwrap());
    builder.setOutputBCFStream(bytes.clone());
    let mut writer = builder.build().unwrap();
    writer.writeHeader(header).unwrap();
    let mut result = Ok(());
    for record in records {
        result = result.and_then(|()| writer.add(record.clone()).map_err(|e| e.to_string()));
    }
    let closed = writer.close().map_err(|e| e.to_string());
    drop(writer);
    let bytes = std::mem::take(&mut *bytes.0.lock().unwrap());
    (bytes, result.and(closed))
}

/// The descriptor and the bytes that Java writes for a string or a list of strings: as many
/// bytes of UTF-8 as the string has UTF-16 units. None if a part is missing.
fn bcf_text(value: &Value) -> Option<Vec<u8>> {
    let parts = match value {
        // VariantContext.decodeValue splits it at each comma, also at one that was escaped.
        Value::String(text) if text.contains(',') => text
            .trim_end_matches(',')
            .split(',')
            .map(str::to_owned)
            .collect(),
        Value::String(text) => vec![text.to_string()],
        Value::List(parts) => parts.iter().map(Value::to_string).collect::<Vec<_>>(),
        _ => return None,
    };
    if parts.iter().any(|part| part == ".") {
        return None;
    }
    // collapseStringList begins with a comma.
    let text = match &parts[..] {
        [text] => text.clone(),
        parts => format!(",{}", parts.join(",")),
    };
    const CHARS: u8 = 7;
    let units = text.encode_utf16().count() as u8;
    let mut bytes = match units {
        0..15 => vec![units << 4 | CHARS],
        // The number follows as an integer of one byte.
        15..=127 => vec![0xf0 | CHARS, 0x11, units],
        _ => return None,
    };
    bytes.extend(&text.as_bytes()[..units.into()]);
    Some(bytes)
}

#[test]
fn info_texts_are_decoded_and_written_like_values() {
    let mut random = Random::new(2);
    let (mut decoded, mut written, mut failed, mut strings) = (0, 0, 0, 0);
    for i in 0..rounds(250) {
        let header = random.vcf_header();
        // Each side has genotypes of its own: after an error, HTSJDK answers the next question about
        // them in another way.
        let (mut plain, vcf_header) = codec(&header);
        let mut codec = codec(&header).0;
        let strict = !random.one_in(3);
        let mut columns = random.vcf_columns(&header, strict);
        if i % 25 == 0 {
            // The writer has a rule of its own for this name.
            columns[7] = random.pick(&["PL=0,10,100", "PL=7", "DP=1;PL=1,2"]).into();
        }
        let columns = columns.join("\t");
        let Ok(Some(record)) = codec.decode(&columns) else {
            continue;
        };
        let reference = with_values(&plain.decode(&columns).unwrap().unwrap());
        look(&mut random, &record);
        let lenient = random.one_in(2);
        let full = [&record, &reference].map(|record| {
            let full = record.fullyDecode(&vcf_header, lenient);
            full.map_err(|e| (e.className().to_owned(), e.to_string()))
        });
        match &full {
            [Ok(a), Ok(b)] => {
                decoded += 1;
                // Likelihoods are only equal to themselves.
                let maps = [a, b].map(|record| format!("{:?}", record.getAttributes()));
                assert_eq!(maps[0], maps[1], "{columns}");
                assert_eq!(a.info_order(), b.info_order(), "{columns}");
                let encoder = VCFEncoder::new(Arc::clone(&vcf_header), true, false);
                let lines = [a, b].map(|record| encoder.encode(record).map_err(|e| e.to_string()));
                assert_eq!(lines[0], lines[1], "{columns}");
                let files = [a, b].map(|record| bcf(&vcf_header, record));
                assert_eq!(files[0], files[1], "{columns}");
            }
            [a, b] => {
                let errors = [a, b].map(|result| result.as_ref().err());
                assert_eq!(errors[0], errors[1], "{columns}");
            }
        }
        // The writer decodes the record itself.
        let copy = codec.decode(&columns).unwrap().unwrap();
        let reference = with_values(&plain.decode(&columns).unwrap().unwrap());
        look(&mut random, &copy);
        let files = [&copy, &reference].map(|record| bcf(&vcf_header, record));
        assert_eq!(files[0], files[1], "{columns}");
        if files[0].1.is_ok() {
            for (name, value) in record.getAttributes() {
                let line = header
                    .lines
                    .iter()
                    .find(|line| line.starts_with(&format!("##INFO=<ID={name},")));
                let text = line.is_some_and(|line| {
                    line.contains("Type=String") || line.contains("Type=Character")
                });
                // PL is written as numbers, and FT is left out.
                let text = text && name != "PL" && name != "FT";
                if let (true, Some(bytes)) = (text, bcf_text(value)) {
                    strings += 1;
                    let mut places = files[0].0.windows(bytes.len());
                    assert!(
                        places.any(|place| place == bytes),
                        "{name} {bytes:?} {columns}"
                    );
                }
            }
        }
        match files[0].1 {
            Ok(()) => written += 1,
            Err(_) => failed += 1,
        }
    }
    assert!(
        decoded > 30 && written > 30 && failed > 30,
        "{decoded} {written} {failed}"
    );
    assert!(strings > 25, "{strings}");
}

type NameMap = JavaHashMap<JavaString, ()>;

fn names(map: &NameMap) -> Vec<String> {
    let text = |name: &JavaString| String::from_utf16(name.units()).unwrap();
    map.iter().map(|(name, ())| text(name)).collect()
}
fn copy(map: &NameMap) -> NameMap {
    let keys: Vec<_> = map.iter().map(|(name, ())| name.clone()).collect();
    JavaHashMap::from_entries(keys.into_iter().map(|name| (name, ())))
}
fn units(name: &str) -> JavaString {
    JavaString::from_units(name.encode_utf16().collect::<Vec<_>>())
}

/// Edits of a record through its builder, with the maps that Java's builder would have.
#[test]
fn info_names_have_the_order_of_a_hash_map() {
    let mut random = Random::new(3);
    let (mut edits, mut unsorted) = (0, 0);
    for _ in 0..rounds(700) {
        let mut header = random.vcf_header();
        header.minor = 2;
        let (mut codec, vcf_header) = codec(&header);
        // Values that a full decoding accepts, and any names
        let count = random.pick(&[1, 5, 13, 14, 25, 49, 100]);
        let mut fields = Vec::new();
        for _ in 0..random.below(count + 1) {
            fields.push(random.order_name());
        }
        let info = match fields.join(";") {
            text if text.is_empty() => ".".to_owned(),
            text => text,
        };
        let mut record = codec.decode(&line(&header, &info)).unwrap().unwrap();
        // AbstractVCFCodec.parseInfo puts the names, and VariantContextBuilder copies the map.
        let mut parsed = NameMap::new();
        fields.iter().for_each(|name| {
            parsed.put(units(name), ());
        });
        let mut model = copy(&parsed);
        let mut calls = Vec::new();
        for _ in 0..random.below(4) {
            if random.one_in(3) {
                // At any time, or only at the end
                assert_eq!(record.info_order(), names(&model), "{calls:?} {info}");
            }
            // A record that is decoded stays as it is, also after edits.
            if random.one_in(6) && !record.isFullyDecoded() {
                if let Ok(full) = record.fullyDecode(&vcf_header, true) {
                    calls.push("decode".to_owned());
                    let mut decoded = NameMap::with_initial_capacity(10).unwrap();
                    for (name, ()) in model.iter() {
                        if name.units() != units("FT").units() {
                            decoded.put(name.clone(), ());
                        }
                    }
                    model = copy(&decoded);
                    record = full;
                    continue;
                }
            }
            // The constructor and the first edit after `make` copy the map.
            let mut builder = VariantContextBuilder::fromVariant(&record);
            model = copy(&model);
            let mut own = true;
            for _ in 0..random.below(30) {
                let name = match random.below(3) {
                    0 => names(&model).first().cloned().unwrap_or_default(),
                    _ => random.order_name(),
                };
                if !std::mem::replace(&mut own, true) {
                    // VariantContextBuilder.makeAttributesModifiable
                    model = copy(&model);
                }
                edits += 1;
                if random.one_in(3) {
                    builder.rmAttribute(&name);
                    calls.push(format!("-{name}"));
                    model.remove(&units(&name));
                } else {
                    builder.attribute(name.as_str(), Value::Boolean(true));
                    model.put(units(&name), ());
                    calls.push(format!("+{name}"));
                }
                if random.one_in(12) {
                    calls.push("make".to_owned());
                    // The next edit copies the map again.
                    let made = builder.make().unwrap();
                    assert_eq!(made.info_order(), names(&model), "{calls:?} {info}");
                    own = false;
                }
            }
            if random.one_in(5) {
                builder = builder.copy();
                calls.push("copy".to_owned());
                model = copy(&model);
            }
            record = builder.make().unwrap();
            calls.push("make".to_owned());
        }
        if !model.order_is_determined() {
            continue;
        }
        let order = names(&model);
        unsorted += usize::from(!order.is_sorted());
        assert_eq!(record.info_order(), order, "{calls:?} {info}");
    }
    assert!(edits > 1000 && unsorted > 200, "{edits} {unsorted}");
}

/// The order of the ids in the messages of FixVcfHeader of Picard 3.5.0 for these columns.
#[test]
fn filters_and_formats_have_the_order_of_their_maps() {
    let mut codec = VCFCodec::new();
    let header = [
        "##fileformat=VCFv4.2",
        "#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ts",
    ];
    codec
        .parseHeaderFromLines(&header[1..], VCFHeaderVersion::VCF4_2)
        .unwrap();
    for (filter, format, call, filters, names) in [
        // The hash codes of Aa and BB are the same, so the first one stays first.
        (
            "BB;Aa",
            "GT:D:A:X3:X4:X5:X6:X7:X8:X9",
            "0/1:1:1",
            "BB Aa",
            "A D",
        ),
        ("Aa;BB", "GT:D:A", "0/1:1:1", "Aa BB", "D A"),
        (
            "C#;Bb;C#",
            "GT:GL:PL:T:P:R1:R2:R3:R4:R5",
            "0/1:-1,-2,-3:1,2,3:1:1:1:.:.:.:.",
            "C# Bb",
            "P T R1",
        ),
        (
            "PASS",
            "GT:DP:GQ:AD:PL:NSC:GB:YFCC:LT:RRP",
            "0/1:3:9:1,2:9,0,9:1:2:3:4:5",
            "",
            "RRP YFCC LT GB NSC",
        ),
        (".", "GT:WY:KC:AOO", "0/1:1:2:3", "", "KC AOO WY"),
        ("Zz;z;Y", "GT:FT:S:N:W1:W2", "0/1:PASS:1:1", "Zz Y z", "S N"),
    ] {
        let line = format!("1\t5\t.\tA\tC\t.\t{filter}\t.\t{format}\t{call}");
        let record = codec.decode(&line).unwrap().unwrap();
        assert_eq!(record.filter_order().join(" "), filters, "{filter}");
        let calls = record.getGenotypes().iterator().unwrap();
        let genotype = calls.as_slice().first().unwrap();
        assert_eq!(genotype.attribute_order().join(" "), names, "{format}");
    }
}

/// More than eight names in one bucket of a small table. Picard writes them to a BCF file in
/// this order.
/// `VariantContextBuilder.attributes` and `CommonInfo.attributes` of HTSJDK: a reference to a map
/// that others may hold, too, or none
type Link = Option<Rc<RefCell<NameMap>>>;

fn link(map: NameMap) -> Link {
    Some(Rc::new(RefCell::new(map)))
}

/// `new HashMap<>()` and `putAll`
fn put_all(entries: &NameMap) -> NameMap {
    let mut map = NameMap::new();
    map.put_all(entries.iter().map(|(name, ())| (name.clone(), ())));
    map
}

/// A builder and the records that share its map, with the references of HTSJDK. Each call is made on
/// both sides, and then each order is compared.
#[test]
fn shared_maps_have_the_order_of_a_hash_map() {
    let mut random = Random::new(8);
    let (mut edits, mut unsorted) = (0, 0);
    for _ in 0..rounds(250) {
        let mut builder = VariantContextBuilder::new();
        builder.chr("1").start(100).stop(100);
        builder.alleleStrings(["A", "C"]).unwrap();
        let mut link_of_builder: Link = None;
        // attributesCanBeModified
        let mut own = false;
        let mut records: Vec<(SharedVariantContext, Link)> = Vec::new();
        let mut calls = Vec::new();
        for _ in 0..random.below(40) {
            let present = link_of_builder.as_ref().map(|map| names(&map.borrow()));
            let present = present.unwrap_or_default();
            let name = match random.below(3) {
                0 if !present.is_empty() => present[random.below(present.len())].clone(),
                _ => random.order_name(),
            };
            let key = units(&name);
            // The map of a caller. Its names count as put one by one.
            let mut given = NameMap::new();
            let mut values = VariantAttributes::new();
            for _ in 0..random.pick(&[0, 3, 14, 40]) {
                let name = random.order_name();
                given.put(units(&name), ());
                values.insert(name, Value::Boolean(true));
            }
            let value = Value::Boolean(true);
            let call = random.below(16);
            let at = random.below(records.len().max(1));
            match call {
                0..=4 => {
                    if !std::mem::replace(&mut own, true) {
                        link_of_builder = match &link_of_builder {
                            Some(map) => link(copy(&map.borrow())),
                            None => link(NameMap::new()),
                        };
                    }
                    let mut map = link_of_builder.as_ref().unwrap().borrow_mut();
                    if call < 4 {
                        builder.attribute(name.as_str(), value);
                        map.put(key, ());
                    } else {
                        builder.rmAttribute(&name);
                        map.remove(&key);
                    }
                }
                5..=7 => {
                    // The map of the builder itself, without a copy
                    let Some(mut view) = builder.getAttributesMut() else {
                        assert!(link_of_builder.is_none());
                        continue;
                    };
                    let mut map = link_of_builder.as_ref().unwrap().borrow_mut();
                    match call {
                        5 => {
                            view.put(name.as_str(), value).unwrap();
                            map.put(key, ());
                        }
                        6 => {
                            view.remove(&name);
                            map.remove(&key);
                        }
                        _ => {
                            view.clear();
                            map.clear();
                        }
                    }
                }
                8 => {
                    builder.putAttributes(&values);
                    let map = link_of_builder.get_or_insert_with(Default::default);
                    let entries = given.iter().map(|(name, ())| (name.clone(), ()));
                    map.borrow_mut().put_all(entries);
                    own = true;
                }
                9 => {
                    builder.attributes(&values);
                    link_of_builder = link(put_all(&given));
                    own = true;
                }
                10 | 11 => {
                    let leave = call == 10;
                    let record = builder.makeShared(leave).unwrap();
                    own &= leave;
                    // CommonInfo does not take an empty map.
                    let shared = link_of_builder.clone();
                    let shared = shared.filter(|map| !map.borrow().is_empty());
                    records.push((record, shared));
                }
                12 => {
                    builder = builder.copy();
                    let old = link_of_builder.take();
                    link_of_builder = match old {
                        Some(map) => link(put_all(&map.borrow())),
                        None => link(NameMap::new()),
                    };
                    own = true;
                }
                _ if records.is_empty() => continue,
                13 | 14 => {
                    let (record, shared) = &mut records[at];
                    let mut map = shared.get_or_insert_with(Default::default).borrow_mut();
                    if call == 13 {
                        record
                            .putAttribute(&mut builder, name.as_str(), value, true)
                            .unwrap();
                        map.put(key, ());
                    } else {
                        record.removeAttribute(&mut builder, &name);
                        map.remove(&key);
                    }
                }
                _ => {
                    let (record, shared) = &mut records[at];
                    if random.one_in(2) {
                        record.clearAttributes();
                        *shared = link(NameMap::new());
                    } else {
                        record.setAttributes(Some(&values));
                        *shared = link(put_all(&given));
                    }
                }
            }
            edits += 1;
            calls.push((call, at, name));
            if random.one_in(3) {
                continue;
            }
            let order = |map: &Link| {
                let map = map.as_ref()?.borrow();
                map.order_is_determined().then(|| names(&map))
            };
            for (record, shared) in &records {
                let found = record.snapshot();
                match (order(shared), shared) {
                    (Some(expected), _) => assert_eq!(found.info_order(), expected, "{calls:?}"),
                    (None, None) => assert!(found.info_order().is_empty(), "{calls:?}"),
                    _ => (),
                }
            }
            if let Some(expected) = order(&link_of_builder) {
                let made = builder.copy().make().unwrap();
                let copied = names(&put_all(&link_of_builder.as_ref().unwrap().borrow()));
                assert_eq!(made.info_order(), copied, "{calls:?}");
                unsorted += usize::from(!expected.is_sorted());
            }
        }
    }
    assert!(edits > 1000 && unsorted > 200, "{edits} {unsorted}");
}

/// The first map of a BCF record has room for the number of INFO fields. If names are repeated,
/// this is more than it gets, so names that share a bucket later can be apart in it.
#[test]
fn repeated_names_in_bcf_have_the_order_of_a_hash_map() {
    let mut random = Random::new(9);
    let mut all: Vec<_> = (0..60).map(|i| format!("K{}", i * 3)).collect();
    all.extend(["AaAa", "AaBB", "BBAa", "BBBB"].map(str::to_owned));
    let mut lines = vec!["##contig=<ID=1,length=1000>".to_owned()];
    for name in &all {
        let line = format!("##INFO=<ID={name},Number=0,Type=Flag,Description=\"d\">");
        lines.push(line);
    }
    lines.push("#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO".to_owned());
    let mut codec = VCFCodec::new();
    let header = codec.parseHeaderFromLines(&lines, VCFHeaderVersion::VCF4_2);
    let header = header.unwrap();
    let mut file = |info: &str| {
        let record = codec.decode(&format!("1\t100\t.\tA\tC\t.\t.\t{info}"));
        let (bytes, result) = bcf(&header, &record.unwrap().unwrap());
        result.unwrap();
        bytes
    };
    let plain = file(".");
    let int = |bytes: &[u8], at: usize| {
        i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
    };
    // Behind the signature and the text of the header: the sizes of two blocks, and the first block
    // with CHROM, POS, the length, QUAL, and the numbers of fields and alleles. INFO is its end.
    let start = 9 + int(&plain, 5);
    let end = start + 8 + int(&plain, start);
    let fields: Vec<_> = all.iter().map(|name| file(name)[end..].to_vec()).collect();
    let mut different = 0;
    for _ in 0..rounds(150) {
        let kinds = 1 + random.below(24);
        let chosen: Vec<_> = (0..kinds).map(|_| random.below(all.len())).collect();
        let mut some: Vec<_> = (0..random.below(150))
            .map(|_| random.pick(&chosen))
            .collect();
        let mut orders = Vec::new();
        for repeated in [true, false] {
            if !repeated {
                let mut seen = Vec::new();
                some.retain(|field| {
                    let new = !seen.contains(field);
                    seen.push(*field);
                    new
                });
            }
            let mut bytes = plain[..end].to_vec();
            some.iter().for_each(|&i| bytes.extend(&fields[i]));
            let size = (bytes.len() - start - 8) as i32;
            bytes[start..start + 4].copy_from_slice(&size.to_le_bytes());
            let count = start + 8 + 16;
            bytes[count..count + 2].copy_from_slice(&(some.len() as u16).to_le_bytes());
            let mut input = PositionalBufferedStream::new(&bytes[..]);
            let mut codec = BCF2Codec::new();
            codec.readHeader(&mut input).unwrap();
            let record = codec.decode(&mut input).unwrap();
            let mut first = NameMap::with_initial_capacity(some.len() as i32).unwrap();
            for &i in &some {
                first.put(units(&all[i]), ());
            }
            let model = put_all(&first);
            assert_eq!(record.info_order(), names(&model), "{some:?}");
            orders.push(names(&model));
        }
        different += usize::from(orders[0] != orders[1]);
    }
    assert!(different > 10, "{different}");
}

/// Undecoded genotypes are written as they are if the lines of their header have the order of the
/// output's. Records of several files in turn must each get the answer for their own header.
#[test]
fn records_of_several_bcf_files_are_written_like_alone() {
    let header =
        |formats: &[&str]| {
            let mut lines = vec!["##contig=<ID=1,length=1000>".to_owned()];
            lines.extend(formats.iter().map(|name| {
                format!("##FORMAT=<ID={name},Number=1,Type=Integer,Description=\"d\">")
            }));
            lines.push("#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\ta\tb".to_owned());
            let mut codec = VCFCodec::new();
            let header = codec.parseHeaderFromLines(&lines, VCFHeaderVersion::VCF4_2);
            (codec, header.unwrap())
        };
    let output = header(&["AA", "BB", "CC", "DD"]).1;
    // The writer sorts the lines: only a missing name changes the numbers of the names behind it.
    let inputs = [
        &["AA", "BB", "CC", "DD"][..],
        &["BB", "CC"],
        &["AA", "BB"],
        &["AA", "DD"],
    ];
    let files: Vec<_> = inputs
        .iter()
        .map(|names| {
            let (mut codec, header) = header(names);
            let line = format!(
                "1\t100\t.\tA\tC\t.\t.\t.\t{}\t1:2\t3:4",
                names[..2].join(":")
            );
            let (bytes, result) = bcf(&header, &codec.decode(&line).unwrap().unwrap());
            result.unwrap();
            bytes
        })
        .collect();
    // Read again for each output: a record keeps its genotypes once they are decoded.
    let read = |i: usize| {
        let mut input = PositionalBufferedStream::new(&files[i][..]);
        let mut codec = BCF2Codec::new();
        codec.readHeader(&mut input).unwrap();
        codec.decode(&mut input).unwrap()
    };
    let file = |chosen: &[usize]| {
        let chosen: Vec<_> = chosen.iter().map(|&i| read(i)).collect();
        let (bytes, result) = bcf_file(&output, &chosen);
        result.unwrap();
        bytes
    };
    let start = file(&[]).len();
    let alone: Vec<_> = (0..4).map(|i| file(&[i])[start..].to_vec()).collect();
    assert!(alone[1] != alone[0] && alone[2] == alone[0] && alone[3] != alone[1]);
    let mut random = Random::new(12);
    for _ in 0..rounds(50) {
        let chosen: Vec<_> = (0..random.below(20)).map(|_| random.below(4)).collect();
        let model: Vec<u8> = chosen.iter().flat_map(|&i| alone[i].clone()).collect();
        assert_eq!(file(&chosen)[start..], model, "{chosen:?}");
    }
}

#[test]
fn many_names_of_one_bucket_have_the_order_of_a_hash_map() {
    let mut header = Random::new(3).vcf_header();
    header.minor = 2;
    let (mut codec, _) = codec(&header);
    let text = "K18;K90;K29;K150;K309;K161;K408;K172;K419";
    let record = codec.decode(&line(&header, text)).unwrap().unwrap();
    let order = "K90 K150 K161 K172 K18 K29 K309 K408 K419";
    assert_eq!(record.info_order().join(" "), order);
}

impl Random {
    /// Any name. Some have the same hash code, but fewer than those that make a tree.
    fn order_name(&mut self) -> String {
        match self.below(4) {
            0 => format!("K{}", self.below(200)),
            1 => ["AaAa", "AaBB", "BBAa", "BBBB"][self.below(4)].to_owned(),
            2 => format!("é{}", self.below(20)),
            _ => {
                let name = INFO[self.below(INFO.len())].0;
                // These need a value.
                if name == "END" { "DB" } else { name }.to_owned()
            }
        }
    }
}

/// `VCFEncoder.write`, loop by loop. The error comes with everything written before it.
fn write_like_java(
    header: &VCFHeader,
    allow: bool,
    trailing: bool,
    vc: &VariantContext,
) -> (String, Result<(), String>) {
    let mut out = String::new();
    let result = append_like_java(header, allow, trailing, vc, &mut out);
    (out, result)
}

fn append_like_java(
    header: &VCFHeader,
    allow: bool,
    trailing: bool,
    vc: &VariantContext,
    out: &mut String,
) -> Result<(), String> {
    let undeclared = |id: &str, field: &str| -> Result<(), String> {
        let place = format!("{}:{}", vc.getContig(), vc.getStart());
        let text = format!("Key {id} found in VariantContext field {field} at {place}");
        if allow {
            Ok(())
        } else {
            Err(text)
        }
    };
    let format_field = |value: &Value| VCFEncoder::formatVCFField(value).map_err(|e| e.to_string());
    *out += &format!("{}\t{}\t{}\t", vc.getContig(), vc.getStart(), vc.getID());
    *out += &vc.getReference().getDisplayString();
    *out += "\t";
    let alts: Vec<_> = vc
        .getAlternateAlleles()
        .iter()
        .map(Allele::getDisplayString)
        .collect();
    *out += &if vc.isVariant() {
        alts.join(",")
    } else {
        ".".to_owned()
    };
    *out += "\t";
    if vc.hasLog10PError() {
        let text = format!("{:.2}", vc.getPhredScaledQual());
        *out += text.strip_suffix(".00").unwrap_or(&text);
    } else {
        *out += ".";
    }
    *out += "\t";
    if vc.isFiltered() {
        let mut filters: Vec<_> = vc.getFilters().iter().map(|f| f.to_string()).collect();
        for filter in &filters {
            if !header.hasFilterLine(filter) {
                undeclared(filter, "FILTER")?;
            }
        }
        filters.sort_by(|a, b| by_utf16(a, b));
        *out += &filters.join(";");
    } else {
        *out += if vc.filtersWereApplied() { "PASS" } else { "." };
    }
    *out += "\t";
    let mut fields: Vec<(&str, String)> = Vec::new();
    for name in vc.info_order() {
        if !header.hasInfoLine(name) {
            undeclared(name, "INFO")?;
        }
        if let Some(text) = format_field(vc.getAttribute(name).unwrap())? {
            fields.push((name, text));
        }
    }
    fields.sort_by(|a, b| by_utf16(a.0, b.0));
    if fields.is_empty() {
        *out += ".";
    }
    for (i, (name, text)) in fields.iter().enumerate() {
        if i > 0 {
            *out += ";";
        }
        *out += name;
        let line = header.getInfoHeaderLine(name);
        let bare = line.is_some_and(|l| l.isFixedCount() && l.getCount().unwrap() == 0);
        if !text.is_empty() && !bare {
            *out += "=";
            *out += text;
        }
    }
    let genotypes = vc.getGenotypes();
    if genotypes.isLazyWithData() {
        if let Some(text) = genotypes.getUnparsedGenotypeData::<String>() {
            *out += "\t";
            *out += &text;
            return Ok(());
        }
    }
    let keys = vc.calcVCFGenotypeKeys(header).map_err(|e| e.to_string())?;
    if keys.is_empty() {
        return Ok(());
    }
    for key in &keys {
        if !header.hasFormatLine(key) {
            undeclared(key, "FORMAT")?;
        }
    }
    *out += "\t";
    *out += &keys.join(":");
    let number = |allele: &Allele| match vc.getAlleles().iter().rposition(|a| a == allele) {
        Some(i) => i.to_string(),
        None => ".".to_owned(),
    };
    let ploidy = vc.getMaxPloidy(2).map_err(|e| e.to_string())?;
    for sample in header.getGenotypeSamples() {
        *out += "\t";
        let missing = GenotypeBuilder::createMissing(sample, ploidy).unwrap();
        let g: &Genotype = match vc.getGenotype(sample.as_str()).map_err(|e| e.to_string())? {
            Some(g) => g,
            None => &missing,
        };
        let mut texts = Vec::new();
        for key in &keys {
            if key == "GT" {
                if !g.isAvailable() {
                    return Err("GTs cannot be missing for some samples".to_owned());
                }
                let calls: Vec<_> = g.getAlleles().iter().map(number).collect();
                *out += &calls.join(if g.isPhased() { "|" } else { "/" });
                continue;
            }
            let text = if key == "FT" {
                Some(g.getFilters().unwrap_or("PASS").to_owned())
            } else if let Some(accessor) = IntGenotypeFieldAccessors::new().getAccessor(key) {
                let values = accessor.getValues(g);
                let values = values.map(|v| v.iter().map(i32::to_string).collect::<Vec<_>>());
                Some(values.map_or(".".to_owned(), |values| values.join(",")))
            } else {
                match g.getExtendedAttribute(key) {
                    Some(value) => format_field(&value)?,
                    None => Some(".".to_owned()),
                }
            };
            texts.extend(text);
        }
        if !trailing {
            while texts
                .last()
                .is_some_and(|text| text.chars().all(|c| ".,".contains(c)))
            {
                texts.pop();
            }
        }
        for (i, text) in texts.iter().enumerate() {
            if i > 0 || keys.iter().any(|key| key == "GT") {
                *out += ":";
            }
            *out += text;
        }
    }
    Ok(())
}

impl Random {
    /// A value of any type that a program can put into a record
    fn value(&mut self) -> Value {
        match self.below(12) {
            0 => Value::Null,
            1 => Value::Missing,
            2 => Value::Integer(self.int() as i32),
            3 => Value::Double(self.pick(&[0.0, 0.005, 0.25, 1.0, -3.5, 1e9, f64::NAN, 1e-30])),
            4 => Value::Boolean(self.one_in(2)),
            5 => Value::Character('x'),
            6 => Value::Integers(self.many(3, |random| random.below(9) as i32)),
            7 => Value::Doubles(self.many(3, |_| 0.5)),
            // A list that begins with an absent flag has no text.
            8 | 9 => Value::List(self.many(3, |random| match random.below(4) {
                0 => Value::Boolean(random.one_in(2)),
                1 => Value::Null,
                2 => Value::Integer(5),
                _ => Value::String("t".into()),
            })),
            _ => Value::String(self.pick(&["", ".", "abc", "a,b", ".,."]).into()),
        }
    }

    fn edited(&mut self, record: &VariantContext) -> VariantContext {
        let mut builder = VariantContextBuilder::fromVariant(record);
        for _ in 0..self.below(4) {
            let value = self.value();
            builder.attribute(self.info_name(), value);
        }
        if self.one_in(6) {
            // Two fields that can fail, in either order
            let broken = Value::List(vec![Value::Boolean(false)]);
            let mut fields = [(self.info_name(), broken), ("XX", Value::Integer(1))];
            fields.rotate_left(self.below(2));
            for (name, value) in fields {
                builder.attribute(name, value);
            }
        }
        if self.one_in(4) {
            builder.rmAttribute(self.info_name());
        }
        if self.one_in(6) {
            builder.filters([self.pick(&["q10", "undeclared"]), "s50"]);
        }
        // Broken genotypes stay text.
        if let (true, Ok(old)) = (self.one_in(3), record.getGenotypes().iterator()) {
            let mut genotypes = Vec::new();
            for g in old {
                if self.one_in(8) {
                    continue;
                }
                let mut g = GenotypeBuilder::fromGenotype(g);
                if self.one_in(3) {
                    let value = self.value();
                    let _ = g.attribute(self.pick(&["HQ", "XS", "YY", "XD"]), value);
                }
                match self.below(12) {
                    0 => _ = g.alleles(Vec::new()),
                    1 => _ = g.filter("q10"),
                    2 => _ = g.noPL().noAD(),
                    3 => _ = g.AD(vec![1, 2, 3]).GQ(3),
                    _ => (),
                }
                genotypes.push(Arc::new(g.make()));
            }
            match self.below(3) {
                0 => genotypes.reverse(),
                1 if genotypes.len() > 1 => genotypes.swap(0, 1),
                _ => (),
            }
            builder.genotypesNoValidation(GenotypesContext::fromGenotypes(genotypes));
        }
        // An END that is no number is refused.
        builder.make().unwrap_or_else(|_| record.clone())
    }
}

#[test]
fn columns_are_written_like_by_the_loops_of_java() {
    let mut random = Random::new(4);
    let (mut fine, mut failed, mut calls) = (0, 0, 0);
    for _ in 0..rounds(300) {
        let header = random.vcf_header();
        let (mut codec, own) = codec(&header);
        // Another header has other samples, or the same ones in another order.
        let other = random.vcf_header();
        let other = self::codec(&other).1;
        let (allow, trailing) = (random.one_in(2), random.one_in(2));
        let mut encoder = VCFEncoder::new(Arc::clone(&own), allow, trailing);
        for _ in 0..5 {
            let strict = random.one_in(2);
            let columns = random.vcf_columns(&header, strict).join("\t");
            let Ok(Some(mut record)) = codec.decode(&columns) else {
                continue;
            };
            if random.one_in(3) {
                // The genotypes are decoded now, and have the look-up of the header.
                let _ = record.getGenotypes().decode();
            }
            if !random.one_in(3) {
                record = random.edited(&record);
            }
            let header = if random.one_in(4) { &other } else { &own };
            if encoder
                .getVCFHeader()
                .is_none_or(|old| !std::ptr::eq(old, &**header))
            {
                encoder.setVCFHeader(Arc::clone(header));
            }
            let mut text = String::new();
            let result = encoder.write(&mut text, &record).map_err(|e| e.to_string());
            let (expected, error) = write_like_java(header, allow, trailing, &record);
            assert_eq!(text, expected, "{columns} {result:?} {error:?}");
            match (&result, &error) {
                (Ok(()), Ok(())) => fine += 1,
                (Err(found), Err(error)) => {
                    failed += 1;
                    assert!(
                        found.starts_with(error.as_str()),
                        "{found} {error} {columns}"
                    );
                }
                _ => panic!("{result:?} {error:?} {columns}"),
            }
            calls += usize::from(!record.getGenotypes().isLazyWithData() && record.hasGenotypes());
        }
    }
    assert!(
        fine > 200 && failed > 100 && calls > 200,
        "{fine} {failed} {calls}"
    );
}
