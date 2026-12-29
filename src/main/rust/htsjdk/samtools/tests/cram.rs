//! CRAM: EQH-CRAM-SERIES, EQH-CRAM-TAGS, EQH-CRAM-NAMES and EQH-CRAM-CONTEXTS.
use super::encoded_records::{decode, Failure};
use super::frames::{cigar_text, header, number, Frame, Item, List, Model};
use crate::htsjdk::samtools::cram::common::CramVersions;
use crate::htsjdk::samtools::cram::compression::fqzcomp::{
    FQZCompDecode, FQZCompEncode, FQZModels, FQZParams, FQZState,
};
use crate::htsjdk::samtools::cram::compression::nametokenisation::{
    NameTokenisationDecode, NameTokenisationEncode, TokenStreams,
};
use crate::htsjdk::samtools::cram::compression::range::RangeCoder;
use crate::htsjdk::samtools::cram::compression::rans::{
    RANSNx16Decode, RANSNx16Encode, RANSNx16Params,
};
use crate::htsjdk::samtools::cram::compression::CompressionUtils;
use crate::htsjdk::samtools::cram::encoding::core::experimental::{
    ExperimentalEncoding, GolombIntegerEncoding, GolombRiceIntegerEncoding,
};
use crate::htsjdk::samtools::cram::encoding::core::{
    BetaIntegerEncoding, CanonicalHuffmanByteEncoding, CanonicalHuffmanIntegerEncoding,
    GammaIntegerEncoding, SubexponentialIntegerEncoding,
};
use crate::htsjdk::samtools::cram::encoding::external::{
    ByteArrayStopEncoding, ExternalByteArrayEncoding, ExternalByteEncoding,
    ExternalIntegerEncoding, ExternalLongEncoding,
};
use crate::htsjdk::samtools::cram::encoding::{
    ByteArrayLenEncoding, CRAMEncoding, FactoryCodec, FactoryEncoding, FactoryReadStreams,
    FactoryValue, FactoryWriteStreams,
};
use crate::htsjdk::samtools::cram::io::{
    BitInputStream, CRAMByteReader, CRAMByteWriter, DefaultBitInputStream, DefaultBitOutputStream,
};
use crate::htsjdk::samtools::cram::structure::{
    CRAMCompressionRecord, CRAMConversionError, CRAMEncodingStrategy, DataSeriesType, ReadTag,
};
use crate::htsjdk::samtools::util::SequenceUtil;
use crate::htsjdk::samtools::ValidationStringency::SILENT;
use crate::testing::{rounds, Random};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::io;

/// An encoding with what a simple model needs to know about it. `u8` is a content ID.
#[derive(Clone, Debug)]
enum Series {
    Byte(u8),
    Int(u8),
    Long(u8),
    /// Bytes without a length: they are read with `readLength`.
    Bytes(u8),
    Stop(u8, u8),
    /// Symbols with the lengths of their codes
    HuffmanByte(Vec<(i32, i32)>),
    HuffmanInt(Vec<(i32, i32)>),
    Beta(i32, i32),
    Gamma(i32),
    Subexponential(i32, i32),
    Golomb(i32, i32),
    Rice(i32, i32),
    Array(Box<Series>, Box<Series>),
}

/// The streams of a slice: bits, and bytes by content ID.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Streams {
    core: Vec<u8>,
    bytes: [Vec<u8>; 3],
}

#[derive(Default)]
struct Writer {
    bits: Vec<bool>,
    bytes: [Vec<u8>; 3],
}

impl Series {
    fn encoding(&self) -> FactoryEncoding {
        let lists = |codes: &[(i32, i32)]| codes.iter().copied().unzip::<_, _, Vec<_>, Vec<_>>();
        match self {
            Self::Byte(id) => ExternalByteEncoding::new((*id).into()).into(),
            Self::Int(id) => ExternalIntegerEncoding::new((*id).into()).into(),
            Self::Long(id) => ExternalLongEncoding::new((*id).into()).into(),
            Self::Bytes(id) => ExternalByteArrayEncoding::new((*id).into()).into(),
            Self::Stop(stop, id) => ByteArrayStopEncoding::new(*stop as i8, (*id).into()).into(),
            Self::HuffmanByte(codes) => {
                let (symbols, lengths) = lists(codes);
                let symbols: Vec<i8> = symbols.iter().map(|&symbol| symbol as i8).collect();
                CanonicalHuffmanByteEncoding::withSignedSymbols(symbols, lengths).into()
            }
            Self::HuffmanInt(codes) => {
                let (symbols, lengths) = lists(codes);
                CanonicalHuffmanIntegerEncoding::new(symbols, lengths).into()
            }
            Self::Beta(offset, bits) => BetaIntegerEncoding::new(*offset, *bits).unwrap().into(),
            Self::Gamma(offset) => GammaIntegerEncoding::new(*offset).into(),
            Self::Subexponential(offset, k) => SubexponentialIntegerEncoding::new(*offset, *k)
                .unwrap()
                .into(),
            Self::Golomb(offset, m) => {
                let encoding =
                    GolombIntegerEncoding::fromSerializedEncodingParams(&[*offset as u8, *m as u8]);
                encoding.unwrap().into()
            }
            Self::Rice(offset, bits) => {
                let params = [*offset as u8, *bits as u8];
                let encoding = GolombRiceIntegerEncoding::fromSerializedEncodingParams(&params);
                encoding.unwrap().into()
            }
            Self::Array(lengths, bytes) => {
                ByteArrayLenEncoding::new(lengths.encoding(), bytes.encoding()).into()
            }
        }
    }
    /// A value that this encoding can hold.
    fn value(&self, random: &mut Random) -> FactoryValue {
        use FactoryValue::{Byte, ByteArray, Integer, Long};
        let bytes = |random: &mut Random, most| random.many(most, |random| random.next() as u8);
        match self {
            Self::Byte(_) => Byte(random.next() as i8),
            Self::Int(_) => Integer(random.wide() as i32),
            Self::Long(_) => Long(random.wide()),
            Self::Bytes(_) => ByteArray(bytes(random, 20)),
            Self::Stop(stop, _) => {
                let mut bytes = bytes(random, 20);
                bytes.retain(|b| b != stop);
                ByteArray(bytes)
            }
            Self::HuffmanByte(codes) => Byte(codes[random.below(codes.len())].0 as i8),
            Self::HuffmanInt(codes) => Integer(codes[random.below(codes.len())].0),
            Self::Beta(offset, bits) => {
                let value = random.next() & ((1 << bits) - 1);
                Integer((value as i32).wrapping_sub(*offset))
            }
            Self::Gamma(offset) => {
                Integer((1 + (random.next() >> random.pick(&[34, 50, 62]))) as i32 - offset)
            }
            Self::Subexponential(offset, _) => {
                Integer((random.next() >> random.pick(&[34, 50, 62, 63])) as i32 - offset)
            }
            Self::Golomb(offset, m) => Integer(random.below(20 * *m as usize + 5) as i32 - offset),
            Self::Rice(offset, bits) => Integer(random.below(20 << bits) as i32 - offset),
            Self::Array(lengths, bytes) => loop {
                // The length has to be one that the other encoding can hold.
                let Integer(length) = lengths.value(random) else {
                    unreachable!()
                };
                if (0..300).contains(&length) {
                    let mut value = Vec::new();
                    while value.len() < length as usize {
                        value.push(random.next() as u8 | 1);
                    }
                    if let Self::Stop(stop, _) = **bytes {
                        value.retain(|b| *b != stop);
                        if value.len() != length as usize {
                            continue;
                        }
                    }
                    return ByteArray(value);
                }
            },
        }
    }
}

impl Random {
    /// Any long, often a small one or one at the end of a range.
    fn wide(&mut self) -> i64 {
        let value = self.next() as i64 >> self.below(64);
        match self.below(6) {
            0 => self.pick(&[
                0,
                -1,
                127,
                128,
                0x3fff,
                0x4000,
                0xffff_ffff,
                i64::MAX,
                i64::MIN,
            ]),
            1 => self.pick(&[
                i32::MAX.into(),
                i32::MIN.into(),
                0x1f_ffff,
                0x20_0000,
                0x0fff_ffff,
            ]),
            _ => value,
        }
    }
    /// Symbols with the lengths of a complete code
    fn codes(&mut self, symbol: impl Fn(&mut Self) -> i32) -> Vec<(i32, i32)> {
        let mut lengths = vec![0];
        for _ in 0..self.pick(&[0, 1, 2, 5, 30]) {
            let at = self.below(lengths.len());
            if lengths[at] < 20 {
                lengths[at] += 1;
                lengths.push(lengths[at]);
            }
        }
        let mut symbols = Vec::new();
        while symbols.len() < lengths.len() {
            let symbol = symbol(self);
            if !symbols.contains(&symbol) {
                symbols.push(symbol);
            }
        }
        symbols.into_iter().zip(lengths).collect()
    }
    fn series(&mut self) -> Series {
        let id = self.below(3) as u8;
        match self.below(14) {
            0 => Series::Byte(id),
            1 => Series::Int(id),
            2 => Series::Long(id),
            3 => Series::Bytes(id),
            4 => Series::Stop(self.pick(&[0, 9, 0xff]), id),
            5 | 6 => Series::HuffmanByte(self.codes(|random| (random.next() as i8).into())),
            7 => Series::HuffmanInt(self.codes(|random| random.wide() as i32)),
            8 => Series::Beta(self.below(9) as i32 - 4, 1 + self.below(12) as i32),
            9 => Series::Gamma(self.below(9) as i32 - 4),
            10 => Series::Subexponential(self.below(9) as i32 - 4, self.below(6) as i32),
            11 => Series::Golomb(
                self.below(9) as i32,
                self.pick(&[2, 3, 4, 5, 8, 10, 64, 100]),
            ),
            12 => Series::Rice(self.below(9) as i32, self.below(7) as i32),
            _ => {
                let lengths = match self.below(4) {
                    0 | 1 => Series::Int(id),
                    2 => Series::HuffmanInt(self.codes(|random| random.below(60) as i32)),
                    _ => Series::Beta(0, 5),
                };
                // Often the stream of the lengths
                let id = if self.one_in(2) {
                    id
                } else {
                    self.below(3) as u8
                };
                Series::Array(Box::new(lengths), Box::new(Series::Bytes(id)))
            }
        }
    }
}

impl Writer {
    fn code(&mut self, codes: &[(i32, i32)], symbol: i32) {
        // Canonical: ascending by length and symbol
        let mut codes = codes.to_vec();
        codes.sort_by_key(|&(symbol, length)| (length, symbol));
        let (mut code, mut last) = (0u32, 0);
        for (other, length) in codes {
            code <<= length - last;
            last = length;
            if other == symbol {
                return self.number(code.into(), length);
            }
            code += 1;
        }
        unreachable!("no such symbol");
    }
    /// The highest bit first
    fn number(&mut self, value: u64, bits: i32) {
        self.bits
            .extend((0..bits).rev().map(|bit| value >> bit & 1 != 0));
    }
    fn write(&mut self, series: &Series, value: &FactoryValue) {
        use FactoryValue::{Byte, ByteArray, Integer, Long};
        match (series, value) {
            (Series::Byte(id), Byte(value)) => self.bytes[usize::from(*id)].push(*value as u8),
            (Series::Int(id), Integer(value)) => {
                let value = *value as u32;
                let out = &mut self.bytes[usize::from(*id)];
                let [a, b, c, d] = value.to_be_bytes();
                match value {
                    0..0x80 => out.push(d),
                    0x80..0x4000 => out.extend([0x80 | c, d]),
                    0x4000..0x20_0000 => out.extend([0xc0 | b, c, d]),
                    0x20_0000..0x1000_0000 => out.extend([0xe0 | a, b, c, d]),
                    // The last byte repeats four bits.
                    _ => {
                        let shifted = [28, 20, 12, 4, 0].map(|bits| (value >> bits) as u8);
                        out.push(0xf0 | shifted[0]);
                        out.extend(&shifted[1..]);
                    }
                }
            }
            (Series::Long(id), Long(value)) => {
                let value = *value as u64;
                let out = &mut self.bytes[usize::from(*id)];
                // As many ones in the first byte as bytes that follow
                let more = (0..8)
                    .find(|more| value >> (7 * (more + 1)) == 0)
                    .unwrap_or(8);
                let bytes = value.to_be_bytes();
                match more {
                    8 => {
                        out.push(0xff);
                        out.extend(bytes);
                    }
                    more => {
                        let first = !(0xff_u8 >> more);
                        out.push(first | if more == 7 { 0 } else { bytes[7 - more] });
                        out.extend(&bytes[8 - more..]);
                    }
                }
            }
            (Series::Bytes(id), ByteArray(value)) => self.bytes[usize::from(*id)].extend(value),
            (Series::Stop(stop, id), ByteArray(value)) => {
                self.bytes[usize::from(*id)].extend(value);
                self.bytes[usize::from(*id)].push(*stop);
            }
            (Series::HuffmanByte(codes), Byte(value)) => self.code(codes, (*value).into()),
            (Series::HuffmanInt(codes), Integer(value)) => self.code(codes, *value),
            (Series::Beta(offset, bits), Integer(value)) => {
                self.number((value + offset) as u64, *bits);
            }
            (Series::Gamma(offset), Integer(value)) => {
                let value = (value + offset) as u64;
                let bits = value.ilog2() as i32;
                self.number(0, bits);
                self.number(value, bits + 1);
            }
            (Series::Subexponential(offset, k), Integer(value)) => {
                let value = (value + offset) as u64;
                let (bits, ones) = match value {
                    value if value < 1 << k => (*k, 0),
                    value => (value.ilog2() as i32, value.ilog2() as i32 - k + 1),
                };
                self.bits.extend((0..ones).map(|_| true));
                self.bits.push(false);
                self.number(value, bits);
            }
            (Series::Golomb(offset, m), Integer(value)) if *m > 1 => {
                let value = value + offset;
                let (ones, rest) = (value / m, value % m);
                self.bits.extend((0..ones).map(|_| true));
                self.bits.push(false);
                // The first remainders have one bit less than the others.
                let bits = m.ilog2() as i32 + 1;
                let short = (1 << bits) - m;
                if rest < short {
                    self.number(rest as u64, bits - 1);
                } else {
                    self.number((rest + short) as u64, bits);
                }
            }
            (Series::Golomb(..), _) => (),
            (Series::Rice(offset, bits), Integer(value)) => {
                let value = value + offset;
                self.bits.extend((0..value >> bits).map(|_| true));
                self.bits.push(false);
                self.number(value as u64, *bits);
            }
            (Series::Array(lengths, bytes), ByteArray(value)) => {
                self.write(lengths, &Integer(value.len() as i32));
                self.write(bytes, &ByteArray(value.clone()));
            }
            _ => unreachable!(),
        }
    }
    fn close(self) -> Streams {
        let byte = |bits: &[bool]| {
            (0..8).fold(0, |byte, i| {
                byte << 1 | u8::from(bits.get(i) == Some(&true))
            })
        };
        Streams {
            core: self.bits.chunks(8).map(byte).collect(),
            bytes: self.bytes,
        }
    }
}

/// Whether a slice has the core stream and those with an ID
type Present = [bool; 4];

type Told<T> = Result<T, String>;
fn told<T>(result: io::Result<T>) -> Told<T> {
    result.map_err(|e| e.to_string())
}

fn write_streams<'a>(
    core: &'a mut DefaultBitOutputStream<Vec<u8>>,
    bytes: &'a mut [CRAMByteWriter; 3],
    present: Present,
) -> FactoryWriteStreams<'a> {
    let mut streams = FactoryWriteStreams::new();
    if present[3] {
        streams = streams.withCore(core);
    }
    for (id, stream) in bytes.iter_mut().enumerate().filter(|(id, _)| present[*id]) {
        streams = streams.withExternal(id as i32, stream);
    }
    streams
}

thread_local! {
    static WARNINGS: Cell<usize> = const { Cell::new(0) };
}

/// The warnings of the experimental encodings
fn count_warnings<T>(operation: impl FnOnce() -> T) -> (T, usize) {
    WARNINGS.set(0);
    let count = |_: &str, _: &str| WARNINGS.set(WARNINGS.get() + 1);
    let result = ExperimentalEncoding::withWarningHandler(count, operation);
    (result, WARNINGS.get())
}

fn bound(codec: &Told<FactoryCodec>) -> Told<()> {
    codec.as_ref().map(|_| ()).map_err(String::clone)
}

/// What binding says, with the number of warnings
type Binding = (Vec<Told<()>>, usize);

/// Values that several series write in turn. With `shared` the codecs live all the time and
/// share the streams, otherwise there is only one codec at a time. In the end each codec has to
/// read, though it has no input.
fn write_all(
    encodings: &[FactoryEncoding],
    values: &[(usize, FactoryValue)],
    present: Present,
    shared: bool,
) -> (Binding, Vec<Told<()>>, Vec<Told<FactoryValue>>, Streams) {
    let mut core = DefaultBitOutputStream::new(Vec::new());
    let mut bytes = [(); 3].map(|()| CRAMByteWriter::new());
    let (mut results, mut reads) = (Vec::new(), Vec::new());
    let binding;
    if shared {
        let streams = write_streams(&mut core, &mut bytes, present);
        let codecs = encodings
            .iter()
            .map(|e| told(e.buildCodec(None, Some(streams.clone()))));
        let (mut codecs, warnings) = count_warnings(|| codecs.collect::<Vec<_>>());
        binding = (codecs.iter().map(bound).collect(), warnings);
        for (at, value) in values {
            results.push(match &mut codecs[*at] {
                Ok(codec) => told(codec.write(value.clone())),
                Err(error) => Err(error.clone()),
            });
        }
        for codec in codecs {
            reads.push(codec.and_then(|mut codec| told(codec.read())));
        }
    } else {
        let codecs = encodings.iter().map(|e| {
            let streams = write_streams(&mut core, &mut bytes, present);
            bound(&told(e.buildCodec(None, Some(streams))))
        });
        binding = count_warnings(|| codecs.collect());
        for (at, value) in values {
            let streams = write_streams(&mut core, &mut bytes, present);
            let codec = encodings[*at].buildCodec(None, Some(streams));
            results.push(told(codec.and_then(|mut codec| codec.write(value.clone()))));
        }
        for encoding in encodings {
            let streams = write_streams(&mut core, &mut bytes, present);
            let codec = encoding.buildCodec(None, Some(streams));
            reads.push(told(codec.and_then(|mut codec| codec.read())));
        }
    }
    core.flush().unwrap();
    let streams = Streams {
        core: core.getRef().clone(),
        bytes: bytes.map(|stream| stream.toByteArray()),
    };
    (binding, results, reads, streams)
}

fn read_streams<'a>(
    core: &'a mut dyn BitInputStream,
    bytes: &'a mut [CRAMByteReader; 3],
    present: Present,
) -> FactoryReadStreams<'a> {
    let mut streams = FactoryReadStreams::new();
    if present[3] {
        streams = streams.withCore(core);
    }
    for (id, stream) in bytes.iter_mut().enumerate().filter(|(id, _)| present[*id]) {
        streams = streams.withExternal(id as i32, stream);
    }
    streams
}

/// What reads and writes return, and where the streams are in the end
type Read = (
    Binding,
    Vec<Told<FactoryValue>>,
    Vec<Told<()>>,
    [i32; 3],
    Vec<bool>,
);

/// Reads, some of them with a length. In the end each codec has to write, though it has no output.
fn read_all(
    encodings: &[FactoryEncoding],
    calls: &[(usize, Option<i32>)],
    input: &Streams,
    present: Present,
    shared: bool,
) -> Read {
    let some = |encoding: &FactoryEncoding| match encoding.valueType() {
        DataSeriesType::BYTE => FactoryValue::Byte(1),
        DataSeriesType::INT => FactoryValue::Integer(1),
        DataSeriesType::LONG => FactoryValue::Long(1),
        DataSeriesType::BYTE_ARRAY => FactoryValue::ByteArray(vec![1]),
    };
    fn call(codec: &mut FactoryCodec, length: Option<i32>) -> Told<FactoryValue> {
        told(match length {
            Some(length) => codec.readLength(length),
            None => codec.read(),
        })
    }
    let mut core = DefaultBitInputStream::new(input.core.as_slice());
    let mut bytes = input.bytes.clone().map(CRAMByteReader::new);
    let (mut results, mut writes) = (Vec::new(), Vec::new());
    let binding;
    if shared {
        let streams = read_streams(&mut core, &mut bytes, present);
        let codecs = encodings
            .iter()
            .map(|e| told(e.buildCodec(Some(streams.clone()), None)));
        let (mut codecs, warnings) = count_warnings(|| codecs.collect::<Vec<_>>());
        binding = (codecs.iter().map(bound).collect(), warnings);
        for (at, length) in calls {
            // Every second call gets storage that was used before.
            let used = results.len() % 2 == 1;
            results.push(match &mut codecs[*at] {
                Ok(codec) if used => told(codec.read_reusing(*length, vec![7; 40])),
                Ok(codec) => call(codec, *length),
                Err(error) => Err(error.clone()),
            });
        }
        for (codec, encoding) in codecs.into_iter().zip(encodings) {
            writes.push(codec.and_then(|mut codec| told(codec.write(some(encoding)))));
        }
    } else {
        let codecs = encodings.iter().map(|e| {
            let streams = read_streams(&mut core, &mut bytes, present);
            bound(&told(e.buildCodec(Some(streams), None)))
        });
        binding = count_warnings(|| codecs.collect());
        for (at, length) in calls {
            let streams = read_streams(&mut core, &mut bytes, present);
            let codec = told(encodings[*at].buildCodec(Some(streams), None));
            results.push(codec.and_then(|mut codec| call(&mut codec, *length)));
        }
        for encoding in encodings {
            let streams = read_streams(&mut core, &mut bytes, present);
            let codec = told(encoding.buildCodec(Some(streams), None));
            writes.push(codec.and_then(|mut codec| told(codec.write(some(encoding)))));
        }
    }
    let rest = std::iter::from_fn(|| core.readBit().ok()).collect();
    let places = bytes.map(|stream| stream.getPosition());
    (binding, results, writes, places, rest)
}

#[test]
fn codecs_of_a_slice_share_its_streams() {
    let mut random = Random::new(1);
    let (mut fine, mut failed, mut unbound, mut warned) = (0, 0, 0, 0);
    for _ in 0..rounds(700) {
        let mut series: Vec<Series> = (0..1 + random.below(5)).map(|_| random.series()).collect();
        // A stream can be missing, or a codec can fail when it is bound.
        let whole = !random.one_in(6);
        if !whole && random.one_in(3) {
            let at = random.below(series.len());
            series[at] = Series::Golomb(0, random.below(2) as i32);
        }
        let (encodings, _) =
            count_warnings(|| series.iter().map(Series::encoding).collect::<Vec<_>>());
        let present = [(); 4].map(|()| whole || !random.one_in(4));
        let mut writer = Writer::default();
        let mut values = Vec::new();
        for _ in 0..random.pick(&[1, 5, 40]) {
            let at = random.below(series.len());
            let value = series[at].value(&mut random);
            writer.write(&series[at], &value);
            values.push((at, value));
        }
        let what = || format!("{series:?} {present:?} {values:?}");
        let expected = writer.close();
        let all = write_all(&encodings, &values, present, true);
        let plain = write_all(&encodings, &values, present, false);
        assert_eq!(all, plain, "{}", what());
        let (binding, results, _, written) = all;
        unbound += usize::from(binding.0.iter().any(Result::is_err));
        warned += usize::from(binding.1 > 0);
        if whole {
            assert!(results.iter().all(Result::is_ok), "{results:?} {}", what());
            assert_eq!(written, expected, "{}", what());
        }

        // The same values are read, and after them whatever there is, up to the end.
        let calls = values
            .iter()
            .map(|(at, value)| match (&series[*at], value) {
                (Series::Bytes(_), FactoryValue::ByteArray(bytes)) => {
                    (*at, Some(bytes.len() as i32))
                }
                _ => (*at, None),
            });
        let mut calls: Vec<_> = calls.collect();
        for _ in 0..random.below(8) {
            let length = random.pick(&[None, None, Some(0), Some(3), Some(-1), Some(1000)]);
            calls.push((random.below(series.len()), length));
        }
        let mut input = expected;
        if random.one_in(3) {
            let at = random.below(4);
            let stream = input.bytes.get_mut(at).unwrap_or(&mut input.core);
            stream.truncate(random.below(stream.len() + 1));
        } else if whole {
            let read = read_all(&encodings, &calls[..values.len()], &input, present, true);
            let read: Vec<_> = read.1.into_iter().map(Result::unwrap).collect();
            assert!(
                read.iter().eq(values.iter().map(|(_, value)| value)),
                "{read:?} {}",
                what()
            );
        }
        let read = read_all(&encodings, &calls, &input, present, true);
        let plain = read_all(&encodings, &calls, &input, present, false);
        assert_eq!(read, plain, "{calls:?} {input:?} {}", what());
        for result in &read.1 {
            *if result.is_ok() {
                &mut fine
            } else {
                &mut failed
            } += 1;
        }
        // Values of another type, or that the encoding cannot hold. Golomb codes write such a
        // number as up to 2^63 bits, in HTSJDK too.
        let strange = (0..3).map(|_| {
            let value = series[random.below(series.len())].value(&mut random);
            (random.below(series.len()), value)
        });
        let endless = |(at, value): &(usize, FactoryValue)| {
            matches!(series[*at], Series::Golomb(..) | Series::Rice(..))
                && matches!(value, FactoryValue::Integer(_))
        };
        let strange: Vec<_> = strange.filter(|call| !endless(call)).collect();
        let shared = write_all(&encodings, &strange, present, true);
        assert_eq!(
            shared,
            write_all(&encodings, &strange, present, false),
            "{strange:?} {}",
            what()
        );
        failed += shared.1.iter().filter(|result| result.is_err()).count();
    }
    assert!(fine > 5000 && failed > 1000, "{fine} {failed}");
    assert!(unbound > 20 && warned > 100, "{unbound} {warned}");
}

/// `ReadTag.getIntegerType`
fn integer_type(value: i64) -> char {
    match value {
        0x8000_0000.. => 'I',
        0x1_0000.. => 'i',
        0x8000.. => 'S',
        0x100.. => 's',
        0x80.. => 'C',
        -0x80.. => 'c',
        -0x8000.. => 's',
        _ => 'i',
    }
}

/// What a tag of a CRAM record says about itself
fn tell_tag(tag: &ReadTag) -> String {
    format!(
        "{} {:?} {} {} {:?}",
        tag.getKey(),
        tag.getKeyAndType(),
        tag.keyType3Bytes(),
        tag.keyType3BytesAsInt,
        tag.getValueAsByteArray().unwrap()
    )
}

/// The same from the encoded tag, and the hash if it does not depend on the place of an array
fn model_tag(key: i16, item: &Item) -> (String, Option<i32>) {
    let latin = |bytes: &[u8]| bytes.iter().map(|&b| char::from(b)).collect::<String>();
    let hash = |text: &str| {
        let step = |hash: i32, unit: u16| hash.wrapping_mul(31).wrapping_add(unit.into());
        text.encode_utf16().fold(0, step)
    };
    let (kind, bytes, value) = match item {
        Item::Text(text) => {
            let mut bytes: Vec<u8> = text.clone();
            bytes
                .iter_mut()
                .filter(|b| !b.is_ascii())
                .for_each(|b| *b = b'?');
            bytes.push(0);
            ('Z', bytes, Some(hash(&latin(text))))
        }
        Item::Char(c) => ('A', vec![*c], Some((*c as i8 as u16).into())),
        Item::Float(bytes) => ('f', bytes.to_vec(), Some(i32::from_le_bytes(*bytes))),
        Item::Int(value) => {
            let kind = integer_type(*value);
            let size = match kind {
                'c' | 'C' => 1,
                's' | 'S' => 2,
                _ => 4,
            };
            let hash = match i32::try_from(*value) {
                Ok(value) => value,
                Err(_) => (value ^ (value >> 32)) as i32,
            };
            (kind, value.to_le_bytes()[..size].to_vec(), Some(hash))
        }
        Item::Array(kind, elements) => {
            let size = match kind.to_ascii_lowercase() {
                b'c' => 1,
                b's' => 2,
                _ => 4,
            };
            let mut bytes = vec![kind.to_ascii_lowercase()];
            bytes.extend((elements.len() as i32 / size).to_le_bytes());
            bytes.extend(elements);
            ('B', bytes, None)
        }
    };
    let [a, b] = key.to_le_bytes();
    let key_text = latin(&[a, b]);
    let id = i32::from_be_bytes([0, a, b, kind as u8]);
    let [colon, short] = [format!("{key_text}:{kind}"), format!("{key_text}{kind}")];
    // Objects.hash
    let code = i32::from(key);
    let hash = value.map(|value| {
        let parts = [
            hash(&key_text),
            hash(&colon),
            hash(&short),
            id,
            kind as i32,
            value,
            code,
            0,
        ];
        parts.iter().fold(1, |hash: i32, part| {
            hash.wrapping_mul(31).wrapping_add(*part)
        })
    });
    (
        format!("{key_text} {:?} {short} {id} {bytes:?}", Some(colon)),
        hash,
    )
}

/// The errors are those of stock Picard's SamFormatConverter for the same records.
#[test]
fn a_damaged_field_fails_the_conversion_with_the_class_of_java() {
    #[derive(Clone, Copy, Debug)]
    enum Damage {
        /// A tag of a type that does not exist
        Unknown,
        /// A number of which two bytes are missing
        Cut,
        /// A tag whose name is a negative number
        Key,
        Cigar,
        /// More bases stated than the record has bytes
        Length,
        /// Ten qualities and all tags are missing.
        Short,
    }
    use Damage::*;
    let bounds = "java.lang.ArrayIndexOutOfBoundsException: Some";
    let kind =
        |c| format!("htsjdk.samtools.SAMFormatException: Some(\"Unrecognized tag type: {c}\")");
    let cut = || "java.nio.BufferUnderflowException: None".to_owned();
    let key = || format!("{bounds}(\"Index -5823 out of bounds for length 32767\")");
    let operator =
        || "java.lang.IllegalArgumentException: Some(\"Unrecognized CigarOperator: 9\")".to_owned();
    let length = |n| format!("{bounds}(\"Index {n} out of bounds for length {n}\")");
    let short =
        || format!("{bounds}(\"arraycopy: last source index 86 out of bounds for byte[76]\")");
    let cases: [(&[Damage], String); 20] = [
        (&[Unknown], kind("q")),
        (&[Cut], cut()),
        (&[Key], key()),
        (&[Cigar], operator()),
        (&[Length], length(103)),
        (&[Short], short()),
        // The first tag decides, and what is cut off is taken from the tag behind it.
        (&[Unknown, Cut], kind("q")),
        (&[Unknown, Key], kind("q")),
        (&[Cut, Key], kind("\\0")),
        // Bases, CIGAR, qualities, tags
        (&[Unknown, Cigar], operator()),
        (&[Cut, Cigar], operator()),
        (&[Key, Cigar], operator()),
        (&[Unknown, Length], length(107)),
        (&[Cut, Length], length(108)),
        (&[Key, Length], length(108)),
        (&[Cigar, Length], length(103)),
        (&[Unknown, Short], short()),
        (&[Cut, Short], short()),
        (&[Key, Short], short()),
        (&[Cigar, Short], operator()),
    ];
    for (damages, expected) in cases {
        let mut frame = Frame {
            reference: 0,
            start: 300,
            mapq: 60,
            flags: 0,
            mate: -1,
            mate_start: -1,
            insert: 0,
            name: b"q00020".to_vec(),
            cigar: vec![50 << 4],
            length: 50,
            bases: vec![0x12; 25],
            quals: vec![30; 50],
            tags: b"RGZg1\0NMc\0XIi\x14\0\0\0".to_vec(),
        };
        for damage in damages {
            match damage {
                Unknown => frame.tags.extend(b"XQq\x01"),
                Cut => frame.tags.extend(b"AZi\x01\x02"),
                Key => frame.tags.extend(b"A\xe9Zv\0"),
                Cigar => frame.cigar = vec![50 << 4 | 9],
                Length => frame.length = 100_000,
                Short => {
                    frame.quals.truncate(40);
                    frame.tags.clear();
                }
            }
        }
        let record = decode(&frame.bytes(), &header(), SILENT)
            .intoReaderRecord()
            .unwrap();
        let error = CRAMCompressionRecord::fromSAMRecord(
            &CramVersions::CRAM_v3,
            &CRAMEncodingStrategy::new(),
            &record,
            Some(&[b'A'; 500]),
            0,
            &HashMap::new(),
        )
        .err();
        let Some(CRAMConversionError::Record(error)) = error else {
            panic!("{damages:?}: {error:?}");
        };
        assert_eq!(error.tell(), expected, "{damages:?}");
    }
}

#[test]
fn tags_of_cram_records_are_those_of_the_record() {
    let header = header();
    let mut random = Random::new(2);
    let mut groups = HashMap::new();
    for group in header.getReadGroups() {
        groups.insert(
            group.getReadGroupId().unwrap().to_owned(),
            groups.len() as i32,
        );
    }
    let reference: Vec<u8> = (0..500).map(|_| random.pick(b"ACGTN")).collect();
    let (mut tags_seen, mut dropped, mut failed) = (0, 0, 0);
    for _ in 0..rounds(700) {
        let style = random.style();
        let mut frame = random.frame(style);
        let mapped = random.one_in(2);
        if mapped {
            // A CIGAR within the reference, with the right MD and NM or others
            frame.reference = 0;
            frame.flags &= !4;
            frame.start = random.below(100) as i32;
            let length = frame.length.clamp(1, 200) as u32;
            (frame.length, frame.bases) = (length as i32, Vec::new());
            frame.bases = (0..length.div_ceil(2))
                .map(|_| random.pick(&[0x11, 0x12, 0x84, 0xf1]))
                .collect();
            frame.quals = vec![30; length as usize];
            let first = random.below(length as usize + 1) as u32;
            frame.cigar = [
                (first, 0),
                (random.below(3) as u32, 2),
                (length - first, random.pick(&[0, 1, 4])),
            ]
            .iter()
            .filter(|(length, _)| *length > 0)
            .map(|(length, operator)| length << 4 | operator)
            .collect();
            if frame.cigar.last().is_some_and(|word| word & 15 == 2) {
                frame.cigar.pop();
            }
        } else {
            frame.flags |= 4;
        }
        let Some(mut list) = List::read(&frame.tags) else {
            continue;
        };
        list.remove(number(*b"RG"));
        if random.one_in(2) {
            list.insert(number(*b"RG"), Item::Text(b"group".to_vec()));
        }
        frame.tags = list.write();
        let record = decode(&frame.bytes(), &header, SILENT)
            .intoReaderRecord()
            .unwrap();
        let computed = mapped.then(|| {
            // Another port of the method that Java calls here
            let cigar = record.getCigar().unwrap();
            let bases = record.getReadBases().unwrap();
            let start = record.getAlignmentStart();
            let tags = SequenceUtil::calculateMdAndNm(
                cigar.getCigarElements(),
                bases,
                &reference,
                0,
                start,
            );
            let tags = tags.unwrap();
            (tags.a, tags.b)
        });
        if let (Some((md, nm)), false) = (&computed, random.one_in(4)) {
            let wrong = |random: &mut Random| i64::from(random.one_in(4));
            list.insert(
                number(*b"NM"),
                Item::Int(i64::from(*nm) + wrong(&mut random)),
            );
            let text = if random.one_in(4) {
                b"7".to_vec()
            } else {
                md.clone().into_bytes()
            };
            list.insert(number(*b"MD"), Item::Text(text));
        }
        if let Some(Item::Text(_) | Item::Char(_) | Item::Array(..)) = list.find(number(*b"NM")) {
            // Java's cast to Number fails.
            list.remove(number(*b"NM"));
        }
        frame.tags = list.write();
        let model = Model::new(&frame);
        let Some(model) = model else {
            continue;
        };
        let what = || format!("{frame:?} {}", cigar_text(&model.cigar));
        let record = decode(&frame.bytes(), &header, SILENT)
            .intoReaderRecord()
            .unwrap();
        let mut strategy: CRAMEncodingStrategy = CRAMEncodingStrategy::new();
        let store = [random.one_in(3), random.one_in(3)];
        strategy.setStoreNM(store[0]);
        strategy.setStoreMD(store[1]);
        let made = CRAMCompressionRecord::fromSAMRecord(
            &CramVersions::CRAM_v3,
            &strategy,
            &record,
            Some(&reference),
            0,
            &groups,
        );
        // SAMTag.makeStringTag looks each key up in an array.
        if let Some((key, _)) = model
            .tags
            .entries()
            .find(|(key, _)| !(0..0x7fff).contains(key))
        {
            let error = format!("Index {key} out of bounds for length 32767");
            let told = made.err().map(|e| e.to_string());
            assert_eq!(told, Some(error), "{}", what());
            failed += 1;
            continue;
        }
        let made = made.unwrap_or_else(|e| panic!("{e} {}", what()));
        let is_kept = |&(key, item): &(i16, &Item)| match (&key.to_le_bytes(), &computed) {
            (b"RG", _) => false,
            (b"NM", Some((_, nm))) if !store[0] => match item {
                Item::Int(value) => value != &i64::from(*nm),
                Item::Float(bytes) => f32::from_le_bytes(*bytes) as i32 != *nm,
                _ => unreachable!(),
            },
            (b"MD", Some((md, _))) if !store[1] => {
                !matches!(item, Item::Text(text) if text == md.as_bytes())
            }
            _ => true,
        };
        let expected: Vec<_> = model.tags.entries().filter(is_kept).collect();
        dropped += model.tags.entries().count() - expected.len();
        let found = made.getTags();
        assert_eq!(
            found.is_some(),
            model.tags.entries().next().is_some(),
            "{}",
            what()
        );
        let found = found.unwrap_or_default();
        assert_eq!(found.len(), expected.len(), "{}", what());
        for (tag, (key, item)) in found.iter().zip(expected) {
            tags_seen += 1;
            let (text, hash) = model_tag(key, item);
            // Before and after somebody has read the spelling with a colon
            let copy = tag.clone();
            let float = matches!(item, Item::Float(bytes) if f32::from_le_bytes(*bytes).is_nan());
            if random.one_in(2) {
                assert_eq!(tell_tag(tag), text, "{}", what());
            }
            assert!(*tag == copy || float, "{text} {}", what());
            if let Some(hash) = hash {
                assert_eq!(
                    (tag.hashCode(), copy.hashCode()),
                    (hash, hash),
                    "{text} {}",
                    what()
                );
            }
            assert_eq!(
                (tell_tag(tag), tell_tag(&copy)),
                (text.clone(), text),
                "{}",
                what()
            );
            let key = tag.getKey();
            let mut other = ReadTag::deriveTypeFromValue(key, tag.getValue().clone()).unwrap();
            assert!(*tag == other || float, "{}", what());
            other.setIndex(1);
            assert!(*tag != other, "{}", what());
        }
        for pair in found.windows(2) {
            assert!(
                pair[0] != pair[1] || pair[0].getKey() == pair[1].getKey(),
                "{}",
                what()
            );
        }
    }
    let counts = [tags_seen, dropped, failed];
    assert!(
        tags_seen > 1000 && dropped > 200 && failed > 10,
        "{counts:?}"
    );
}

/// `NameTokenisationEncode.EncodeToken`, which owns its texts
#[derive(Clone)]
struct Token {
    kind: u8,
    actual: String,
    relative: String,
    value: i32,
}

/// The names of a block as HTSJDK splits them
fn tokenise(names: &[String]) -> Vec<Vec<Token>> {
    let token = |kind, actual: &str, relative: &str| Token {
        kind,
        actual: actual.to_owned(),
        relative: relative.to_owned(),
        value: relative.parse().unwrap_or(0),
    };
    let mut index = HashMap::new();
    let mut frequencies = [0usize; 256];
    let mut all: Vec<Vec<Token>> = Vec::new();
    for (n, name) in names.iter().enumerate() {
        if let Some(first) = index.get(name) {
            let distance: usize = n - first;
            all.push(vec![token(
                TokenStreams::TOKEN_DUP,
                "",
                &distance.to_string(),
            )]);
            continue;
        }
        let mut tokens = vec![token(
            TokenStreams::TOKEN_DIFF,
            "",
            if n == 0 { "0" } else { "1" },
        )];
        index.insert(name, n);
        let mut rest = name.as_str();
        while !rest.is_empty() {
            let word = |c: char| c.is_ascii_alphanumeric();
            let end = if rest.starts_with(word) {
                rest.find(|c| !word(c)).unwrap_or(rest.len()).min(9)
            } else {
                rest.find(word).unwrap_or(rest.len())
            };
            let (part, tail) = rest.split_at(end);
            rest = tail;
            let digits = part.bytes().all(|b| b.is_ascii_digit());
            let mut kind = match part {
                _ if digits && part.starts_with('0') => TokenStreams::TOKEN_DIGITS0,
                _ if digits => TokenStreams::TOKEN_DIGITS,
                _ if part.encode_utf16().count() == 1 => TokenStreams::TOKEN_CHAR,
                _ => TokenStreams::TOKEN_STRING,
            };
            let at = tokens.len();
            let previous = n.checked_sub(1).map(|before| &all[before]);
            let previous = previous
                .filter(|previous| previous.len() > at + 1)
                .map(|p| &p[at]);
            let mut new = token(kind, part, part);
            if let Some(before) = previous {
                let same = |plain, delta| kind == plain && [plain, delta].contains(&before.kind);
                if before.actual == part {
                    new = token(TokenStreams::TOKEN_MATCH, part, "");
                } else {
                    let zeroes = same(TokenStreams::TOKEN_DIGITS0, TokenStreams::TOKEN_DELTA0)
                        && before.actual.len() == part.len();
                    if zeroes || same(TokenStreams::TOKEN_DIGITS, TokenStreams::TOKEN_DELTA) {
                        let distance =
                            part.parse::<i32>().unwrap() - before.actual.parse::<i32>().unwrap();
                        frequencies[at] += 1;
                        if (0..256).contains(&distance) && frequencies[at] > n / 2 {
                            kind = if zeroes {
                                TokenStreams::TOKEN_DELTA0
                            } else {
                                TokenStreams::TOKEN_DELTA
                            };
                            new = token(kind, part, &distance.to_string());
                        }
                    }
                }
            }
            tokens.push(new);
        }
        tokens.push(token(TokenStreams::TOKEN_END, "", ""));
        all.push(tokens);
    }
    all
}

/// `distributeTokensForPosition`: the streams of one column
fn column(all: &[Vec<Token>], at: usize) -> BTreeMap<u8, Vec<u8>> {
    let mut streams: BTreeMap<u8, Vec<u8>> = BTreeMap::new();
    streams.insert(TokenStreams::TOKEN_TYPE, Vec::new());
    for token in all.iter().filter_map(|tokens| tokens.get(at)) {
        streams
            .get_mut(&TokenStreams::TOKEN_TYPE)
            .unwrap()
            .push(token.kind);
        let bytes = match token.kind {
            TokenStreams::TOKEN_STRING => {
                let ascii = |c: char| if c.is_ascii() { c as u8 } else { b'?' };
                token.relative.chars().map(ascii).chain([0]).collect()
            }
            TokenStreams::TOKEN_CHAR => vec![token.relative.encode_utf16().next().unwrap() as u8],
            TokenStreams::TOKEN_DELTA | TokenStreams::TOKEN_DELTA0 => vec![token.value as u8],
            TokenStreams::TOKEN_MATCH | TokenStreams::TOKEN_END => continue,
            _ => token.value.to_le_bytes().to_vec(),
        };
        streams.entry(token.kind).or_default().extend(bytes);
        if token.kind == TokenStreams::TOKEN_DIGITS0 {
            let length = token.relative.len() as u8;
            streams
                .entry(TokenStreams::TOKEN_DZLEN)
                .or_default()
                .push(length);
        }
    }
    streams
}

impl Random {
    fn names(&mut self) -> Vec<Vec<u8>> {
        let mut names: Vec<Vec<u8>> = Vec::new();
        let ascii = !self.one_in(4);
        let step = self.pick(&[1, 1, 90, 300]);
        let mut number = self.below(2000);
        let steady = self.one_in(3);
        // Usually one width with leading zeroes
        let digits = self.pick(&[1, 5, 6]);
        for _ in 0..self.pick(&[1, 2, 9, 60]) {
            let name = match if steady { 12 } else { self.below(12) } {
                0 if !names.is_empty() => names[self.below(names.len())].clone(),
                1 => Vec::new(),
                2 => self.many(30, |random| random.pick(b"aZ09:_ .0129")),
                3 => (0..self.below(30)).map(|_| self.pick(b"0019")).collect(),
                4 if !ascii => {
                    let parts = self.many(5, |random| {
                        random.pick(&[
                            "\u{e9}",
                            "a",
                            "\u{20ac}",
                            "\u{1f600}",
                            "1",
                            ":",
                            "\u{e9}\u{e9}",
                        ])
                    });
                    parts.concat().into_bytes()
                }
                // Not UTF-8
                5 if !ascii => b"a\xff:1".to_vec(),
                6 => names.last().cloned().unwrap_or_default(),
                _ => {
                    number += match self.below(6) {
                        0 => self.pick(&[255, 256, 257]),
                        _ => self.below(step + 1),
                    };
                    let width = if self.one_in(8) { 7 } else { digits };
                    let lane = if steady { 1 } else { self.below(3) };
                    format!("run1:{lane}:{number:0width$}:{}", self.below(400)).into_bytes()
                }
            };
            names.push(name);
        }
        names
    }
}

#[test]
fn names_have_the_token_streams_of_java() {
    let mut random = Random::new(3);
    let mut seen = BTreeMap::new();
    let mut encoder = NameTokenisationEncode::new();
    for _ in 0..rounds(12) {
        let names = random.names();
        let separator = random.pick(&[0, b'\n']);
        let mut block = Vec::new();
        for name in &names {
            block.extend(name);
            block.push(separator);
        }
        if random.one_in(8) {
            // A name without its separator is left out.
            block.extend(b"rest");
        }
        let arith = random.one_in(2);
        let what = || {
            format!(
                "{arith} {:?}",
                names
                    .iter()
                    .map(|n| String::from_utf8_lossy(n))
                    .collect::<Vec<_>>()
            )
        };
        let packed = encoder.compress(&block, arith, separator).unwrap();
        if random.one_in(8) {
            let new = NameTokenisationEncode::new().compress(&block, arith, separator);
            assert_eq!(packed, new.unwrap(), "{}", what());
        }
        let (head, mut rest) = packed.split_at(9);
        let mut expected = (block.len() as i32).to_le_bytes().to_vec();
        expected.extend((names.len() as i32).to_le_bytes());
        expected.push(arith.into());
        assert_eq!(head, expected, "{}", what());
        let count = names.len() as i32;
        let streams = TokenStreams::new(&mut rest, arith.into(), count).unwrap();
        let texts: Vec<_> = names
            .iter()
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect();
        let tokens = tokenise(&texts);
        for at in 0..tokens.iter().map(Vec::len).max().unwrap() {
            let mut expected = column(&tokens, at);
            for kind in &expected[&TokenStreams::TOKEN_TYPE] {
                *seen.entry(*kind).or_insert(0) += 1;
            }
            let others = expected.len() > 1;
            let types = expected.get_mut(&TokenStreams::TOKEN_TYPE).unwrap();
            if let ([_, rest @ ..], true) = (types.as_slice(), others && types.len() > 1) {
                if rest.iter().all(|kind| *kind == TokenStreams::TOKEN_MATCH) {
                    // This stream is left out, and the reader fills it for all names.
                    types.resize(names.len(), TokenStreams::TOKEN_MATCH);
                }
            }
            let found = streams.getStreamsForPos(at as i32).unwrap();
            let found: BTreeMap<u8, Vec<u8>> = (0..)
                .zip(found)
                .filter_map(|(kind, stream)| {
                    let bytes = stream.as_ref()?.get_ref().to_vec();
                    Some((kind, bytes))
                })
                .collect();
            assert_eq!(found, expected, "column {at} {}", what());
        }
        if names.iter().all(|name| name.is_ascii()) {
            let back = NameTokenisationDecode::new()
                .uncompress(&packed, separator)
                .unwrap();
            // The buffer has the length of the block, also if its end was no name.
            let whole = names
                .iter()
                .flat_map(|name| [name.as_slice(), &[separator]].concat());
            let mut whole: Vec<u8> = whole.collect();
            whole.resize(block.len(), 0);
            assert_eq!(back, whole, "{}", what());
        }
    }
    let kinds = [
        TokenStreams::TOKEN_STRING,
        TokenStreams::TOKEN_CHAR,
        TokenStreams::TOKEN_DIGITS0,
        TokenStreams::TOKEN_DUP,
        TokenStreams::TOKEN_DIFF,
        TokenStreams::TOKEN_DIGITS,
        TokenStreams::TOKEN_DELTA,
        TokenStreams::TOKEN_DELTA0,
        TokenStreams::TOKEN_MATCH,
        TokenStreams::TOKEN_END,
    ];
    assert!(
        kinds.iter().all(|kind| seen.get(kind) > Some(&2)),
        "{seen:?}"
    );
}

/// Blocks with alphabets that change, so that a table of symbols has old rows
#[test]
fn a_used_encoder_writes_like_a_new_one() {
    let mut random = Random::new(4);
    let mut encoder = RANSNx16Encode::new();
    let mut orders = [0, 0];
    for _ in 0..rounds(250) {
        let low = random.below(200) as u8;
        let width = random.pick(&[1, 2, 5, 17, 56]);
        let length = random.pick(&[1, 3, 4, 31, 33, 130, 1000]) + random.below(9);
        let mut last = 0;
        let data: Vec<u8> = (0..length)
            .map(|_| {
                if !random.one_in(3) {
                    last = random.below(width) as u8;
                }
                low + last
            })
            .collect();
        // All flags but NOSZ, which leaves out the size
        let flags = random.next() as i32 & 0xed;
        orders[flags as usize & 1] += 1;
        let params = || RANSNx16Params::new(flags);
        let used = encoder.compress(&data, params()).unwrap();
        let new = RANSNx16Encode::new().compress(&data, params()).unwrap();
        assert_eq!(used, new, "{flags:#x} {data:?}");
        let back = RANSNx16Decode::new().uncompress(&used);
        assert_eq!(back.unwrap(), data, "{flags:#x} {data:?}");
    }
    assert!(orders[0] > 50 && orders[1] > 50, "{orders:?}");
}

/// `FQZCompDecode.uncompress` with a model for each of the 65,536 contexts from the start
fn decode_qualities(mut data: &[u8]) -> io::Result<Vec<u8>> {
    let data = &mut data;
    let size = CompressionUtils::readUint7(data)?;
    *data = &data[1..];
    let mut params = FQZParams::new(data)?;
    let mut models = FQZModels::new(&params)?;
    let mut state = FQZState::new();
    let mut coder = RangeCoder::new();
    coder.rangeDecodeStart(data)?;
    let mut out: Vec<u8> = Vec::new();
    let mut context = 0;
    let bounds = || io::Error::new(io::ErrorKind::InvalidData, "bounds");
    while out.len() < size as usize {
        if state.getBases() == 0 {
            state.resizeArrays(state.getReadOrdinal());
            FQZCompDecode::decodeFQZNewRecord(
                data,
                &mut coder,
                &mut models,
                &mut params,
                &mut state,
            )?;
            let length = state.getRecordLength();
            let at = state.getReadOrdinal() as usize - 1;
            if state.getIsDuplicate() {
                for _ in 0..length {
                    let from = out.len().checked_sub(length as usize).ok_or_else(bounds)?;
                    if out.len() == size as usize {
                        return Err(bounds());
                    }
                    out.push(out[from]);
                }
                if length < 0 {
                    return Err(bounds());
                }
                state.setBases(0);
                state.setIsDuplicate(false);
                state.getQualityLengthArrayMut()[at] = length;
                context = 0;
                continue;
            }
            state.resizeArrays(state.getReadOrdinal());
            state.getQualityLengthArrayMut()[at] = length;
            context = 0;
        }
        let quality = models.getQualityMut()[context as usize].modelDecode(data, &mut coder)?;
        let block = &params.getFQZParamList()[state.getSelectorTable() as usize];
        let value = if block.isDoQmap() {
            *block
                .getQualityMap()
                .get(quality as usize)
                .ok_or_else(bounds)?
        } else {
            quality
        };
        out.push(value as u8);
        context = FQZCompDecode::fqzUpdateContext(block, &mut state, quality)?;
    }
    if params.getFQZFlags().doReverse() {
        FQZCompDecode::reverseQualities(&mut out, size, &state)?;
    }
    Ok(out)
}

#[test]
fn qualities_are_decoded_like_with_all_contexts() {
    let mut random = Random::new(5);
    let (mut good, mut damaged, mut failed) = (0, 0, 0);
    for _ in 0..rounds(8) {
        let equal = random.one_in(3);
        let usual = 1 + random.below(60);
        let mut lengths = Vec::new();
        let mut data: Vec<u8> = Vec::new();
        let most = random.pick(&[2, 8, 42, 94]);
        for _ in 0..1 + random.below(12) {
            let length = if equal { usual } else { 1 + random.below(60) };
            if random.one_in(5) && data.len() >= length {
                data.extend_from_within(data.len() - length..);
            } else {
                data.extend((0..length).map(|_| random.below(most) as u8));
            }
            lengths.push(length as i32);
        }
        let flags: Vec<i32> = lengths
            .iter()
            .map(|_| random.pick(&[0, 16, 128, 144]))
            .collect();
        let flags = random.one_in(2).then_some(flags.as_slice());
        let packed = FQZCompEncode::new()
            .compressWithFlags(&data, &lengths, flags)
            .unwrap();
        let what = || format!("{lengths:?} {flags:?} {data:?}");
        assert_eq!(
            FQZCompDecode::uncompress(&packed).unwrap(),
            data,
            "{}",
            what()
        );
        assert_eq!(decode_qualities(&packed).unwrap(), data, "{}", what());
        good += 1;
        // Any bytes decode to something, and so reach contexts that the encoder never uses.
        for _ in 0..3 {
            let mut bytes = packed.clone();
            for _ in 0..1 + random.below(4) {
                let from = random.pick(&[4, 4, bytes.len() / 2]);
                let at = from + random.below(bytes.len() - from);
                bytes[at] ^= 1 << random.below(8);
            }
            let (found, expected) = (FQZCompDecode::uncompress(&bytes), decode_qualities(&bytes));
            assert_eq!(found.as_ref().ok(), expected.as_ref().ok(), "{bytes:?}");
            damaged += 1;
            failed += usize::from(found.is_err());
        }
    }
    assert!(
        good > 6 && damaged - failed > 3,
        "{good} {damaged} {failed}"
    );
}
