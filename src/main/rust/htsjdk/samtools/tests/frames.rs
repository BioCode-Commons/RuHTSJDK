//! Random alignments as a BAM file stores them, and a small model of HTSJDK's `BAMRecord` and
//! `BAMRecordCodec.encode`. The model shares no code with the library.
use crate::htsjdk::samtools::{SAMFileHeader, SAMReadGroupRecord, SAMSequenceRecord, SAMTagValue};
use crate::testing::Random;
use std::sync::Arc;

pub(super) type Key = [u8; 2];

/// HTSJDK compares tags as `short`.
pub(super) fn number(key: Key) -> i16 {
    i16::from_le_bytes(key)
}

/// The value of a tag. An integer has no type of its own, because the encoder chooses it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Item {
    Text(Vec<u8>),
    Char(u8),
    Int(i64),
    Float([u8; 4]),
    Array(u8, Vec<u8>),
}

fn width(kind: u8) -> usize {
    match kind.to_ascii_lowercase() {
        b'a' | b'c' => 1,
        b's' => 2,
        _ => 4,
    }
}

impl Item {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Text(text) => {
                out.push(b'Z');
                out.extend(text);
                out.push(0);
            }
            Self::Char(c) => out.extend([b'A', *c]),
            Self::Float(bytes) => {
                out.push(b'f');
                out.extend(bytes);
            }
            Self::Array(kind, bytes) => {
                // F is read as an unsigned array of floats and written as f.
                out.extend([b'B', if *kind == b'F' { b'f' } else { *kind }]);
                out.extend(((bytes.len() / width(*kind)) as i32).to_le_bytes());
                out.extend(bytes);
            }
            Self::Int(n) => {
                // getIntegerType: the largest types are asked first.
                let kind = match *n {
                    2_147_483_648.. => b'I',
                    65_536.. => b'i',
                    32_768.. => b'S',
                    256.. => b's',
                    128.. => b'C',
                    -128.. => b'c',
                    -32_768.. => b's',
                    _ => b'i',
                };
                out.push(kind);
                out.extend(&n.to_le_bytes()[..width(kind)]);
            }
        }
    }

    /// A value for `setAttribute`, integers in any class that can be written.
    pub(super) fn value(&self, random: &mut Random) -> (SAMTagValue, bool) {
        let value = match self {
            Self::Text(text) => {
                SAMTagValue::String(text.iter().map(|&b| char::from(b)).collect::<String>())
            }
            // HTSJDK casts the signed byte.
            Self::Char(c) => SAMTagValue::Character(*c as i8 as u16),
            Self::Float(bytes) => SAMTagValue::Float(f32::from_le_bytes(*bytes)),
            Self::Int(n) => {
                // The encoder casts the values of C to Integer and those of I to Long.
                let small = !(128..256).contains(n);
                match random.below(6) {
                    0 if small => SAMTagValue::Long(*n),
                    1 if small && i16::try_from(*n).is_ok() => SAMTagValue::Short(*n as i16),
                    2 if i8::try_from(*n).is_ok() => SAMTagValue::Byte(*n as i8),
                    _ => match i32::try_from(*n) {
                        Ok(n) => SAMTagValue::Integer(n),
                        Err(_) => SAMTagValue::Long(*n),
                    },
                }
            }
            Self::Array(kind, bytes) => {
                let value = match kind.to_ascii_lowercase() {
                    b'c' => bytes.clone().into(),
                    b's' => numbers(bytes, i16::from_le_bytes).into(),
                    b'i' => numbers(bytes, i32::from_le_bytes).into(),
                    _ => numbers(bytes, f32::from_le_bytes).into(),
                };
                // An array of floats is refused as an unsigned one.
                return (value, kind.is_ascii_uppercase() && *kind != b'F');
            }
        };
        (value, false)
    }
}

fn numbers<const N: usize, T>(bytes: &[u8], number: fn([u8; N]) -> T) -> Vec<T> {
    let (chunks, _) = bytes.as_chunks::<N>();
    chunks.iter().map(|&bytes| number(bytes)).collect()
}

/// The linked list of `SAMBinaryTagAndValue`, with places instead of references. A node that
/// `insert` has replaced stays reachable from the variable `tail` of `readTags`.
#[derive(Clone, Debug, Default)]
pub(super) struct List {
    nodes: Vec<(i16, Item, Option<usize>)>,
    head: Option<usize>,
}

impl List {
    pub(super) fn insert(&mut self, key: i16, item: Item) -> usize {
        let new = self.nodes.len();
        let (mut before, mut next) = (None, self.head);
        while let Some(at) = next.filter(|&at| self.nodes[at].0 < key) {
            (before, next) = (Some(at), self.nodes[at].2);
        }
        if let Some(same) = next.filter(|&at| self.nodes[at].0 == key) {
            next = self.nodes[same].2;
        }
        self.nodes.push((key, item, next));
        match before {
            Some(before) => self.nodes[before].2 = Some(new),
            None => self.head = Some(new),
        }
        new
    }
    pub(super) fn remove(&mut self, key: i16) {
        let mut before: Option<usize> = None;
        let mut here = self.head;
        while let Some(at) = here {
            let next = self.nodes[at].2;
            if self.nodes[at].0 == key {
                match before {
                    Some(before) => self.nodes[before].2 = next,
                    None => self.head = next,
                }
                return;
            }
            (before, here) = (here, next);
        }
    }
    pub(super) fn entries(&self) -> impl Iterator<Item = (i16, &Item)> {
        let mut here = self.head;
        std::iter::from_fn(move || {
            let (key, item, next) = &self.nodes[here?];
            here = *next;
            Some((*key, item))
        })
    }
    pub(super) fn find(&self, key: i16) -> Option<&Item> {
        // The search ends at a larger key.
        self.entries()
            .take_while(|entry| entry.0 <= key)
            .find(|entry| entry.0 == key)
            .map(|entry| entry.1)
    }
    pub(super) fn array_mut(&mut self, key: i16) -> Option<&mut Vec<u8>> {
        let mut here = self.head;
        while let Some(at) = here {
            if self.nodes[at].0 == key {
                return match &mut self.nodes[at].1 {
                    Item::Array(_, bytes) => Some(bytes),
                    _ => None,
                };
            }
            here = self.nodes[at].2;
        }
        None
    }

    /// `readTags`, or None for a damaged block.
    pub(super) fn read(mut bytes: &[u8]) -> Option<Self> {
        let mut list = Self::default();
        let mut tail: Option<usize> = None;
        while !bytes.is_empty() {
            let (&[a, b, kind], rest) = bytes.split_first_chunk()?;
            let text = |bytes: &[u8]| bytes.iter().position(|&b| b == 0);
            let (item, length) = match kind {
                b'Z' => (Item::Text(rest[..text(rest)?].to_vec()), text(rest)? + 1),
                b'H' => {
                    let digits = &rest[..text(rest)?];
                    let digit = |b: u8| char::from(b).to_digit(16).map(|n| n as u8);
                    let bytes = digits.chunks(2).map(|pair| match *pair {
                        [high, low] => Some(digit(high)? << 4 | digit(low)?),
                        _ => None,
                    });
                    (
                        Item::Array(b'c', bytes.collect::<Option<_>>()?),
                        digits.len() + 1,
                    )
                }
                b'A' => (Item::Char(*rest.first()?), 1),
                b'f' => (Item::Float(*rest.first_chunk()?), 4),
                b'B' => {
                    let (&[kind, a, b, c, d], rest) = rest.split_first_chunk()?;
                    let count = usize::try_from(i32::from_le_bytes([a, b, c, d])).ok()?;
                    if !b"cCsSiIfF".contains(&kind) {
                        return None;
                    }
                    let size = count.checked_mul(width(kind))?;
                    (Item::Array(kind, rest.get(..size)?.to_vec()), 5 + size)
                }
                b'c' | b'C' | b's' | b'S' | b'i' | b'I' => {
                    let size = width(kind);
                    let mut wide = [0; 8];
                    wide[..size].copy_from_slice(rest.get(..size)?);
                    let shift = 64 - 8 * size as u32;
                    let value = i64::from_le_bytes(wide);
                    let signed = kind.is_ascii_lowercase();
                    let value = if signed {
                        value << shift >> shift
                    } else {
                        value
                    };
                    (Item::Int(value), size)
                }
                _ => return None,
            };
            bytes = &rest[length..];
            let key = i16::from_le_bytes([a, b]);
            match tail {
                Some(last) if key > list.nodes[last].0 => {
                    list.nodes.push((key, item, None));
                    let new = list.nodes.len() - 1;
                    list.nodes[last].2 = Some(new);
                    tail = Some(new);
                }
                _ => {
                    let new = list.insert(key, item);
                    tail = tail.or(Some(new));
                }
            }
        }
        Some(list)
    }
    pub(super) fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (key, item) in self.entries() {
            out.extend(key.to_le_bytes());
            item.write(&mut out);
        }
        out
    }
}

/// One alignment of a BAM file. The counts in it can contradict the parts.
#[derive(Clone, Debug)]
pub(super) struct Frame {
    pub reference: i32,
    /// From 0 on, as in the file.
    pub start: i32,
    pub mapq: u8,
    pub flags: u16,
    pub mate: i32,
    pub mate_start: i32,
    pub insert: i32,
    /// Without the NUL.
    pub name: Vec<u8>,
    pub cigar: Vec<u32>,
    pub length: i32,
    /// Two bases in a byte.
    pub bases: Vec<u8>,
    pub quals: Vec<u8>,
    pub tags: Vec<u8>,
}

pub(super) const OPERATORS: &[u8; 9] = b"MIDNSHP=X";

pub(super) fn consumes_read(op: u32) -> bool {
    matches!(op, 0 | 1 | 4 | 7 | 8)
}

fn consumes_reference(op: u32) -> bool {
    matches!(op, 0 | 2 | 3 | 7 | 8)
}

pub(super) fn cigar_text(cigar: &[u32]) -> String {
    if cigar.is_empty() {
        return "*".to_owned();
    }
    let operator = |word: u32| char::from(OPERATORS[(word & 15) as usize]);
    let elements = cigar.iter();
    elements
        .map(|&w| format!("{}{}", w >> 4, operator(w)))
        .collect()
}

impl Frame {
    pub(super) fn variable(&self) -> Vec<u8> {
        let mut out = [self.name.as_slice(), b"\0"].concat();
        out.extend(self.cigar.iter().flat_map(|word| word.to_le_bytes()));
        out.extend(&self.bases);
        out.extend(&self.quals);
        out.extend(&self.tags);
        out
    }
    /// With the length in front. The bin is not that of the place, and nobody reads it.
    pub(super) fn bytes(&self) -> Vec<u8> {
        let variable = self.variable();
        let mut out = Vec::with_capacity(36 + variable.len());
        out.extend((32 + variable.len() as i32).to_le_bytes());
        out.extend(self.reference.to_le_bytes());
        out.extend(self.start.to_le_bytes());
        out.extend([self.name.len() as u8 + 1, self.mapq]);
        out.extend(0x1234_u16.to_le_bytes());
        out.extend((self.cigar.len() as u16).to_le_bytes());
        out.extend(self.flags.to_le_bytes());
        for n in [self.length, self.mate, self.mate_start, self.insert] {
            out.extend(n.to_le_bytes());
        }
        out.extend(variable);
        out
    }
}

pub(super) const REFERENCES: [(&str, i32); 4] = [
    ("one", 1_000_000),
    ("two", 248_956_422),
    // The last position that has a bin, and a sequence without bins.
    ("three", 1 << 29),
    ("long", i32::MAX),
];

pub(super) fn header() -> Arc<SAMFileHeader> {
    let mut header = SAMFileHeader::new();
    for (name, length) in REFERENCES {
        let sequence = SAMSequenceRecord::new(name, length).unwrap();
        header.addSequence(sequence).unwrap();
    }
    for group in ["a", "group", "group2"] {
        let mut record = SAMReadGroupRecord::new(group);
        record.setSample(Some("sample"));
        header.addReadGroup(record).unwrap();
    }
    Arc::new(header)
}

pub(super) const KEYS: [&Key; 20] = [
    b"RG", b"RG", b"PG", b"NM", b"MD", b"AS", b"XS", b"OQ", b"MC", b"MQ", b"SA", b"DT", b"X0",
    b"BC", b"UQ", b"HI", b"MI", b"\xffZ", b"A\x80", b"~~",
];

/// How far an alignment is from those that the shortcuts take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Style {
    /// Nearly all shortcuts apply.
    Simple,
    /// Strings, integers and characters as tags, in their order.
    Usual,
    Any,
}
use Style::{Any, Simple, Usual};

impl Random {
    pub(super) fn style(&mut self) -> Style {
        self.pick(&[Simple, Usual, Any, Any])
    }
    pub(super) fn key(&mut self) -> Key {
        if self.one_in(40) {
            return *b"CG";
        }
        *self.pick(&KEYS)
    }
    pub(super) fn text(&mut self, most: usize) -> Vec<u8> {
        self.many(most, |random| b'!' + random.below(94) as u8)
    }

    /// A value and its bytes in a file: the type can be wider than the encoder would choose.
    pub(super) fn item(&mut self, style: Style) -> (Item, Vec<u8>) {
        let mut out = Vec::new();
        if style == Simple {
            let kind = self.pick(b"ccC");
            let value = self.pick(&[0, 5, 127, 128, 250, 255]);
            let number = if kind == b'c' {
                i64::from(value as i8)
            } else {
                i64::from(value)
            };
            return match self.below(2) {
                0 => (Item::Int(number), vec![kind, value]),
                _ => {
                    let item = Item::Text(self.text(12));
                    item.write(&mut out);
                    (item, out)
                }
            };
        }
        let item = match self.below(if style == Usual { 8 } else { 16 }) {
            0..=2 => Item::Text(self.text(12)),
            3..=6 => Item::Int(self.int().clamp(-1 << 31, (1 << 32) - 1)),
            7 => Item::Char(self.pick(b"+-A\x7f\xe9")),
            8 => Item::Float(
                self.pick(&[0.0_f32, -0.0, 1.5, f32::MAX, f32::NAN])
                    .to_le_bytes(),
            ),
            9 => Item::Text(self.many(300, |random| 1 + random.below(255) as u8)),
            10 => Item::Text(match self.below(3) {
                0 => vec![b'x'; 5000],
                1 => vec![b'x'; 66_000],
                _ => Vec::new(),
            }),
            11 => {
                let bytes = self.many(5, |random| random.next() as u8);
                out.push(b'H');
                out.extend(bytes.iter().flat_map(|b| format!("{b:02X}").into_bytes()));
                out.push(0);
                Item::Array(b'c', bytes)
            }
            _ => {
                let kind = self.pick(b"cCsSiIfF");
                let count = self.many(6, |_| ()).len() * width(kind);
                Item::Array(kind, (0..count).map(|_| self.next() as u8).collect())
            }
        };
        if let (Item::Int(n), true) = (&item, self.one_in(3)) {
            let fits: Vec<u8> = [(b's', -32_768..=32_767), (b'S', 0..=65_535)]
                .into_iter()
                .chain([(b'i', -1 << 31..=(1 << 31) - 1), (b'I', 0..=(1 << 32) - 1)])
                .chain([(b'C', 0..=255)])
                .filter(|(_, range)| range.contains(n))
                .map(|(kind, _)| kind)
                .collect();
            let kind = self.pick(&fits);
            out.push(kind);
            out.extend(&n.to_le_bytes()[..width(kind)]);
        }
        if out.is_empty() {
            item.write(&mut out);
        }
        (item, out)
    }

    pub(super) fn tags(&mut self, style: Style) -> Vec<u8> {
        let most = if self.one_in(8) { 20 } else { 6 };
        let mut tags = self.many(most, |random| {
            let key = random.key();
            // A read group is mostly a string and one of the header.
            if key == *b"RG" && !random.one_in(8) {
                let group = random.pick(&["a", "group", "group2", "absent"]);
                return (key, [b"Z", group.as_bytes(), b"\0"].concat());
            }
            (key, random.item(style).1)
        });
        if style != Any || !self.one_in(4) {
            tags.sort_by_key(|tag| number(tag.0));
            if style != Any || !self.one_in(4) {
                tags.dedup_by_key(|tag| tag.0);
            }
            if tags.len() > 1 && self.one_in(8) {
                // Only the order or one key is unusual.
                let at = self.below(tags.len());
                match self.below(3) {
                    0 => tags.reverse(),
                    1 => tags.rotate_left(at),
                    _ => tags.push(tags[at].clone()),
                }
            }
        }
        tags.into_iter()
            .flat_map(|(key, value)| [key.as_slice(), &value].concat())
            .collect()
    }

    /// A CIGAR for this many bases, seldom one that does not fit.
    pub(super) fn cigar(&mut self, length: usize) -> Vec<u32> {
        let word = |length: usize, op: u32| (length as u32) << 4 | op;
        match self.below(16) {
            0..=6 if length > 0 => vec![word(length, 0)],
            7 => Vec::new(),
            8 => vec![word(length, 4), word(1 + self.below(50), 3)],
            9 => self.many(5, |random| {
                word(random.below(length + 2), random.below(9) as u32)
            }),
            10 if length >= 40 => {
                // Around the largest number that the shortcuts take
                let count = 62 + self.below(5);
                let mut words: Vec<_> = (0..count / 2)
                    .flat_map(|_| [word(1, 0), word(2, 2)])
                    .collect();
                words.push(word(length - count / 2, 7));
                words
            }
            _ => {
                let mut words = Vec::new();
                let mut left = length;
                while left > 0 {
                    let op = self.pick(&[0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
                    let count = 1 + self.below(if consumes_read(op) { left } else { 30 });
                    words.push(word(count, op));
                    left -= if consumes_read(op) { count } else { 0 };
                }
                words
            }
        }
    }

    pub(super) fn qualities(&mut self, length: usize) -> Vec<u8> {
        let mut quals: Vec<_> = (0..length).map(|_| self.below(60) as u8).collect();
        if let Some(first) = quals.first_mut() {
            *first = match self.below(12) {
                0 => 255,
                1 => 254,
                2 => 93,
                _ => *first,
            };
        }
        if self.one_in(16) {
            quals.fill(255);
        }
        quals
    }

    pub(super) fn name(&mut self) -> Vec<u8> {
        match self.below(24) {
            0 => Vec::new(),
            1 => vec![b'n'; 254],
            2 => b"caf\xe9".to_vec(),
            3 => b"a\0b".to_vec(),
            _ => [b"read".as_slice(), &self.text(9)].concat(),
        }
    }

    /// An alignment without a contradiction between its parts and their lengths.
    pub(super) fn frame(&mut self, style: Style) -> Frame {
        let length = match self.below(12) {
            0 if style == Any => 0,
            1 => 1,
            2 => 257 + self.below(300),
            _ => 2 + self.below(60),
        };
        let reference = self.pick(&[0, 0, 0, 1, 1, 2, 3, -1]);
        let last = REFERENCES
            .get(reference as usize)
            .map_or(1, |r| r.1.min(1 << 29) as usize);
        let place = |random: &mut Self| match random.below(8) {
            0 => -1,
            1 => 0,
            2 => last as i32 - 1000,
            3 => (random.below(1 + (last >> 14)) << 14) as i32 - 5,
            _ => random.below(last - last / 2) as i32,
        };
        let mut bases: Vec<_> = (0..length.div_ceil(2)).map(|_| self.next() as u8).collect();
        if length % 2 == 1 && !self.one_in(6) {
            // The unused half of the last byte
            *bases.last_mut().unwrap() &= 0xf0;
        }
        let mut cigar = self.cigar(length);
        if style != Any && self.one_in(2) {
            cigar = vec![(length as u32) << 4];
        }
        let flags = match self.below(6) {
            0 => self.next() as u16 & 0xfff,
            1 => 4,
            _ => self.pick(&[99, 147, 83, 163, 65, 129, 1024 + 99, 16, 0]),
        };
        Frame {
            reference,
            start: place(self),
            mapq: self.pick(&[0, 1, 60, 127, 128, 254, 255]),
            flags,
            mate: if self.one_in(3) {
                self.pick(&[-1, 0, 1, 2, 3])
            } else {
                reference
            },
            mate_start: place(self),
            insert: self.int().clamp(-1 << 31, (1 << 31) - 1) as i32,
            name: self.name(),
            cigar,
            length: length as i32,
            bases,
            quals: self.qualities(length),
            tags: {
                let usual = style == Any && self.one_in(3);
                let style = if usual { Usual } else { style };
                let style = if self.one_in(20) { Any } else { style };
                self.tags(style)
            },
        }
    }

    /// Change a few bytes behind the length of the frame, or cut it. The length stays right.
    pub(super) fn damage(&mut self, bytes: &mut Vec<u8>) {
        match self.below(4) {
            0 => bytes.truncate(36 + self.below(bytes.len() - 35)),
            1 => {
                // A length: name, CIGAR or bases
                let at = self.pick(&[12, 16, 17, 20, 21, 23]);
                bytes[at] = self.next() as u8;
            }
            _ => {
                for _ in 0..=self.below(3) {
                    // Mostly among the tags, which are the last part
                    let from = if self.one_in(4) { 36 } else { bytes.len() / 2 };
                    let from = from.max(36).min(bytes.len() - 1);
                    let at = from + self.below(bytes.len() - from);
                    bytes[at] = match self.below(3) {
                        0 => 0,
                        1 => self.pick(b"ZABcCsSiIfHz"),
                        _ => bytes[at] ^ (1 << self.below(8)),
                    };
                }
            }
        }
        let length = bytes.len() as i32 - 4;
        bytes[..4].copy_from_slice(&length.to_le_bytes());
    }
}

const LONG: usize = 65_535;
pub(super) const CG: i16 = i16::from_le_bytes(*b"CG");

/// S over the whole read and N stand for a CIGAR in the tag CG.
fn is_sentinel(cigar: &[u32], length: i32) -> bool {
    let whole = |word: u32| length == 0 || word >> 4 == length as u32;
    matches!(*cigar, [soft, skip] if soft & 15 == 4 && skip & 15 == 3 && whole(soft))
}

fn covered(cigar: &[u32], counts: fn(u32) -> bool) -> i32 {
    let words = cigar.iter().filter(|&&word| counts(word & 15));
    words.fold(0, |sum, word| sum.wrapping_add((word >> 4) as i32))
}

/// `BAMRecord` with everything decoded, and `BAMRecordCodec.encode` for it.
#[derive(Clone, Debug)]
pub(super) struct Model {
    /// The variable part of the frame, until a setter makes it stale.
    pub block: Option<Vec<u8>>,
    pub reference: i32,
    pub start: i32,
    pub mapq: i32,
    pub flags: i32,
    pub mate: i32,
    pub mate_start: i32,
    pub insert: i32,
    pub name: Vec<u8>,
    pub cigar: Vec<u32>,
    /// Not always the number of bases: `setReadString("*")` keeps the length of the frame.
    pub length: i32,
    /// `mReadLengthValid`
    pub length_of_frame: bool,
    /// As letters.
    pub bases: Vec<u8>,
    pub quals: Vec<u8>,
    pub tags: List,
}

const BASES: &[u8; 16] = b"=ACMGRSVTWYHKDBN";

impl Model {
    /// None if the tags or a CIGAR in CG are damaged.
    pub(super) fn new(frame: &Frame) -> Option<Self> {
        let nibble = |i: usize| frame.bases[i / 2] >> (4 * (1 - i % 2)) & 15;
        let bases = (0..frame.length as usize).map(|i| BASES[usize::from(nibble(i))]);
        let mut tags = List::read(&frame.tags)?;
        let mut cigar = frame.cigar.clone();
        let mut block = Some(frame.variable());
        if let (true, Some(item)) = (is_sentinel(&cigar, frame.length), tags.find(CG)) {
            let Item::Array(b'i' | b'I', words) = item else {
                return None;
            };
            cigar = numbers(words, u32::from_le_bytes);
            if cigar.len() <= LONG {
                return None;
            }
            tags.remove(CG);
            block = None;
        }
        Some(Self {
            block,
            reference: frame.reference,
            start: frame.start.wrapping_add(1),
            mapq: i32::from(frame.mapq),
            flags: i32::from(frame.flags),
            mate: frame.mate,
            mate_start: frame.mate_start.wrapping_add(1),
            insert: frame.insert,
            name: frame.name.clone(),
            cigar,
            length: frame.length,
            length_of_frame: true,
            bases: bases.collect(),
            quals: if frame.quals.first() == Some(&255) {
                Vec::new()
            } else {
                frame.quals.clone()
            },
            tags,
        })
    }

    pub(super) fn unmapped(&self) -> bool {
        self.flags & 4 != 0
    }
    /// `getAlignmentEnd`
    pub(super) fn end(&self) -> i32 {
        if self.unmapped() {
            return 0;
        }
        let covered = covered(&self.cigar, consumes_reference);
        self.start.wrapping_add(covered).wrapping_sub(1)
    }
    pub(super) fn set_bases(&mut self, bases: Vec<u8>) {
        (self.length, self.length_of_frame) = (bases.len() as i32, false);
        (self.bases, self.block) = (bases, None);
    }
    pub(super) fn set_tag(&mut self, key: i16, item: Option<Item>) {
        match item {
            Some(item) => {
                self.tags.insert(key, item);
            }
            None => self.tags.remove(key),
        }
        self.block = None;
    }

    /// The bin, 0 if there is none, or None for an error.
    fn bin(&self) -> Option<u16> {
        let long = usize::try_from(self.reference).is_ok_and(|i| REFERENCES[i].1 > 1 << 29);
        if self.start == 0 || long {
            return Some(0);
        }
        let start = self.start.wrapping_sub(1);
        let end = match self.end() {
            ..=0 => start.wrapping_add(1),
            end => end,
        };
        if start > 1 << 29 || end > 1 << 29 {
            return None;
        }
        let last = end.wrapping_sub(1);
        let levels = [(14, 4681), (17, 585), (20, 73), (23, 9), (26, 1)];
        let bin = levels
            .into_iter()
            .find(|(shift, _)| start >> shift == last >> shift)
            .map_or(0, |(shift, first)| first + (start >> shift));
        Some(bin as u16)
    }

    /// The frame that is written, or None for an error.
    pub(super) fn encode(&self) -> Option<Vec<u8>> {
        if self.cigar.len() > LONG {
            let mut short = self.clone();
            let bytes = self.cigar.iter().flat_map(|word| word.to_le_bytes());
            short.set_tag(CG, Some(Item::Array(b'i', bytes.collect())));
            short.cigar = vec![
                (covered(&self.cigar, consumes_read) as u32) << 4 | 4,
                (covered(&self.cigar, consumes_reference) as u32) << 4 | 3,
            ];
            return short.encode();
        }
        let length = self.length as usize;
        let mut out = vec![0; 4];
        out.extend(self.reference.to_le_bytes());
        out.extend(self.start.wrapping_sub(1).to_le_bytes());
        out.push(u8::try_from(self.name.len() + 1).ok()?);
        out.push(u8::try_from(self.mapq).ok()?);
        out.extend(self.bin()?.to_le_bytes());
        out.extend((self.cigar.len() as u16).to_le_bytes());
        out.extend(u16::try_from(self.flags).ok()?.to_le_bytes());
        for n in [
            self.length,
            self.mate,
            self.mate_start.wrapping_sub(1),
            self.insert,
        ] {
            out.extend(n.to_le_bytes());
        }
        let size;
        if let Some(block) = &self.block {
            size = block.len();
            out.extend(block);
        } else {
            if self.quals.len() != length && !self.quals.is_empty() {
                return None;
            }
            out.extend(&self.name);
            out.push(0);
            out.extend(self.cigar.iter().flat_map(|word| word.to_le_bytes()));
            let codes: Option<Vec<_>> = self.bases.iter().map(|b| code(*b)).collect();
            let pairs = codes?;
            let pairs = pairs.chunks(2);
            out.extend(pairs.map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0)));
            if self.quals.is_empty() {
                out.resize(out.len() + length, 255);
            }
            out.extend(&self.quals);
            let tags = self.tags.write();
            out.extend(&tags);
            // The length counts the bases that the record claims to have.
            size = self.name.len()
                + 1
                + 4 * self.cigar.len()
                + length.div_ceil(2)
                + length
                + tags.len();
        }
        out[..4].copy_from_slice(&(32 + size as i32).to_le_bytes());
        Some(out)
    }
}

fn code(base: u8) -> Option<u8> {
    if base == b'.' {
        return Some(15);
    }
    let same = |b: &u8| *b == base.to_ascii_uppercase();
    BASES.iter().position(same).map(|code| code as u8)
}
