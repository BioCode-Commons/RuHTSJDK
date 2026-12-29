/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Little-endian BAM auxiliary-field codec. Reads are bounded by the requested
//! byte range, including array payloads and null-terminated strings.
#![allow(non_snake_case)]

use super::{
    util::{heap_limit, BinaryCodec, StringUtil},
    SAMBinaryTagAndValue as Node, SAMTagValue as Value, TagValueAndUnsignedArrayFlag,
    ValidationStringency,
};
use std::{fmt, io};

#[derive(Debug)]
pub enum SAMTagCodecError {
    Format(String),
    IllegalArgument(String),
    NumberFormat(String),
    ClassCast(String),
    NegativeArraySize(String),
    /// The JVM cannot make an array of this length, and says this.
    ArrayTooLarge(&'static str),
    BufferUnderflow,
    IndexOutOfBounds,
    Io(io::Error),
}
impl SAMTagCodecError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Format(_) => "htsjdk.samtools.SAMFormatException",
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
            Self::ClassCast(_) => "java.lang.ClassCastException",
            Self::NegativeArraySize(_) => "java.lang.NegativeArraySizeException",
            Self::ArrayTooLarge(_) => "java.lang.OutOfMemoryError",
            Self::BufferUnderflow => "java.nio.BufferUnderflowException",
            Self::IndexOutOfBounds => "java.lang.IndexOutOfBoundsException",
            Self::Io(_) => "htsjdk.samtools.util.RuntimeIOException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::BufferUnderflow | Self::IndexOutOfBounds => None,
            Self::ArrayTooLarge(s) => Some((*s).into()),
            Self::Format(s)
            | Self::IllegalArgument(s)
            | Self::NumberFormat(s)
            | Self::ClassCast(s)
            | Self::NegativeArraySize(s) => Some(s.clone()),
            Self::Io(e) => Some(e.to_string()),
        }
    }
}
impl fmt::Display for SAMTagCodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .as_deref()
                .unwrap_or_else(|| self.className()),
        )
    }
}
impl std::error::Error for SAMTagCodecError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        if let Self::Io(e) = self {
            Some(e)
        } else {
            None
        }
    }
}
impl From<io::Error> for SAMTagCodecError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
use SAMTagCodecError as Error;

pub struct BinaryTagCodec<'w, 's> {
    output: &'w mut BinaryCodec<'s>,
}
impl<'w, 's> BinaryTagCodec<'w, 's> {
    pub fn new(output: &'w mut BinaryCodec<'s>) -> Self {
        Self { output }
    }

    pub fn getTagValueType(value: &Value) -> Result<char, Error> {
        if let Some(number) = value.asInteger() {
            return match number {
                -128..=127 => Ok('c'),
                128..=255 => Ok('C'),
                -32768..=-129 | 256..=32767 => Ok('s'),
                32768..=65535 => Ok('S'),
                -2147483648..=-32769 | 65536..=2147483647 => Ok('i'),
                2147483648..=4294967295 => Ok('I'),
                _ if number < 0 => Err(Error::IllegalArgument(
                    "Integer attribute value too negative to be encoded in BAM".to_owned(),
                )),
                _ => Err(Error::IllegalArgument(
                    "Integer attribute value too large to be encoded in BAM".to_owned(),
                )),
            };
        }
        Ok(match value {
            Value::String(_) => 'Z',
            Value::Character(_) => 'A',
            Value::Float(_) => 'f',
            _ => 'B',
        })
    }
    pub fn getTagSize(value: &Value) -> Result<i32, Error> {
        let size = match value {
            Value::String(text) if text.is_ascii() => (text.len() as i32).wrapping_add(1),
            Value::String(text) => (text.encode_utf16().count() as i32).wrapping_add(1),
            Value::ByteArray(a) => (a.len() as i32).wrapping_add(5),
            Value::ShortArray(a) => (a.len() as i32).wrapping_mul(2).wrapping_add(5),
            Value::IntArray(a) => (a.len() as i32).wrapping_mul(4).wrapping_add(5),
            Value::FloatArray(a) => (a.len() as i32).wrapping_mul(4).wrapping_add(5),
            _ => match Self::getTagValueType(value)? {
                'c' | 'C' | 'A' => 1,
                's' | 'S' => 2,
                _ => 4,
            },
        };
        Ok(size.wrapping_add(3))
    }
    pub fn writeTag(&mut self, tag: i16, value: &Value, unsigned: bool) -> Result<(), Error> {
        let out = &mut *self.output;
        out.writeShort(tag)?;
        let kind = Self::getTagValueType(value)?;
        out.writeByte(kind as u8)?;
        if let Some(n) = value.asInteger() {
            match kind {
                'i' => out.writeInt(n as i32)?,
                'I' => out.writeUInt(n)?,
                's' => out.writeShort(n as i16)?,
                'S' => out.writeUShort(n as i32)?,
                'c' => out.writeByte(n as i8)?,
                'C' => {
                    // The upstream 'C' branch explicitly casts to boxed Integer.
                    if !matches!(value, Value::Integer(_)) {
                        let class = value.className();
                        return Err(Error::ClassCast(format!("class {class} cannot be cast to class java.lang.Integer ({class} and java.lang.Integer are in module java.base of loader 'bootstrap')")));
                    }
                    out.writeUByte(n as i16)?;
                }
                _ => unreachable!("Integer classification returned a non-integer type"),
            }
            return Ok(());
        }
        match value {
            Value::String(text) => out.writeString(text, false, true)?,
            Value::Character(c) => out.writeByte(*c)?,
            Value::Float(f) => out.writeFloat(*f)?,
            Value::ByteArray(a) => a.read(|values| {
                out.writeByte(if unsigned { b'C' } else { b'c' })?;
                out.writeInt(values.len() as i32)?;
                out.writeBytes(values)
            })?,
            Value::ShortArray(a) => a.read(|values| {
                out.writeByte(if unsigned { b'S' } else { b's' })?;
                out.writeInt(values.len() as i32)?;
                for &x in values {
                    out.writeShort(x)?;
                }
                Ok::<_, io::Error>(())
            })?,
            Value::IntArray(a) => a.read(|values| {
                out.writeByte(if unsigned { b'I' } else { b'i' })?;
                out.writeInt(values.len() as i32)?;
                for &x in values {
                    out.writeInt(x)?;
                }
                Ok::<_, io::Error>(())
            })?,
            Value::FloatArray(a) => a.read(|values| {
                out.writeByte(b'f')?;
                out.writeInt(values.len() as i32)?;
                for &x in values {
                    out.writeFloat(x)?;
                }
                Ok::<_, io::Error>(())
            })?,
            _ => unreachable!("Integer values are handled above"),
        }
        Ok(())
    }

    // Walk strictly ordered wire tags and merge already checked edits in
    // binary tag order. A C below 128 is re-encoded as c by writeTag.
    pub(super) fn insert_missing_strings(
        input: &[u8],
        edits: &[(i16, Option<&str>)],
        out: &mut Vec<u8>,
    ) -> Option<()> {
        Self::merge_scalars::<false>(input, edits, out, None).map(|_| ())
    }

    // Equivalence: EQH-MATE-TAGS
    // Mate replacement uses the same canonical integer widths as writeTag.
    pub(super) fn replace_mate_tags(
        input: &[u8],
        cigar: Option<&str>,
        quality: u8,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        let edits = [
            (i16::from_le_bytes(*b"MC"), cigar),
            (i16::from_le_bytes(*b"MQ"), None),
        ];
        Self::merge_scalars::<false>(input, &edits, out, Some(quality)).map(|_| ())
    }

    // Return the RG range in the staged tag buffer. Any previous program
    // or duplicate type, even an empty string, requires normal processing.
    pub(super) fn stage_program(
        input: &[u8],
        program: &str,
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        let edits = [
            (i16::from_le_bytes(*b"PG"), Some(program)),
            (i16::from_le_bytes(*b"DT"), None),
        ];
        Self::merge_scalars::<true>(input, &edits, out, None)
    }

    // Equivalence: EQH-TAG-EDITS
    /// The tags as `writeTag` puts out their list after the new strings were set. A tag that is
    /// there already, or one that the index does not take, needs the list itself.
    pub(super) fn insert_unordered_strings(
        input: &[u8],
        edits: &[(i16, &str)],
        out: &mut Vec<u8>,
    ) -> Option<()> {
        let index = ScalarTags::skim(input)?;
        if edits.iter().any(|&(key, _)| index.contains(key)) {
            return None;
        }
        let texts: Vec<_> = edits
            .iter()
            .map(|&(key, value)| (key, string_field(key, value)))
            .collect();
        let fields: Vec<_> = texts
            .iter()
            .map(|(key, field)| (*key, field.as_slice()))
            .collect();
        index.rewrite(input, &fields, out).map(|_| ())
    }

    // Equivalence: EQH-TAG-EDITS
    /// Append the tags of a trimmed read. BI and BD are as long as the read, and RG leads to a flow order.
    pub(super) fn canonical_trim_tags(input: &[u8], out: &mut Vec<u8>) -> Option<()> {
        let index = ScalarTags::skim(input)?;
        if [b"BI", b"BD"]
            .iter()
            .any(|&key| index.contains(i16::from_le_bytes(*key)))
        {
            return None;
        }
        let mut tags = Vec::with_capacity(input.len());
        index.rewrite(input, &[], &mut tags)?;
        out.append(&mut tags);
        Some(())
    }

    // Equivalence: EQH-TAG-EDITS
    /// In a final pass without a new PG, even the removal of an absent DT makes HTSJDK write the
    /// tags anew. Keep an existing PG and return the place of the text of RG.
    pub(super) fn stage_without_dt(
        input: &[u8],
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        let index = ScalarTags::skim(input)?;
        if index.contains(i16::from_le_bytes(*b"DT")) {
            return None;
        }
        let index = index.rewrite(input, &[], out)?;
        Some(index.text_range(out, i16::from_le_bytes(*b"RG")))
    }

    // Equivalence: EQH-TAG-EDITS
    /// Replace a PG that has the text `previous`, wherever it is, if there is no DT.
    pub(super) fn replace_program(
        input: &[u8],
        previous: &str,
        replacement: &str,
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        const PG: i16 = i16::from_le_bytes(*b"PG");
        let index = ScalarTags::skim(input)?;
        if index.contains(i16::from_le_bytes(*b"DT")) || index.string(input, PG)?? != previous {
            return None;
        }
        let field = string_field(PG, replacement);
        let index = index.rewrite(input, &[(PG, &field)], out)?;
        Some(index.text_range(out, i16::from_le_bytes(*b"RG")))
    }

    // Equivalence: EQH-TAG-EDITS
    // For a private final writer, order bounded wire spans instead of
    // allocating a linked list and then converting its values back to BAM.
    // Only distinct printable keys without CG, PG or DT are eligible.
    pub(super) fn stage_wide_program(
        input: &[u8],
        read_len: usize,
        program: &str,
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        const PG: i16 = i16::from_le_bytes(*b"PG");
        const RG: i16 = i16::from_le_bytes(*b"RG");
        if input.len() > 4096 {
            return None;
        }
        let mut spans = [(0i16, 0u16, 0u16); 32];
        let mut n = 0;
        Self::scan_ascii_tags(input, read_len, |key, _, offset| {
            if key == PG || key == i16::from_le_bytes(*b"DT") {
                return None;
            }
            if n > 0 {
                spans[n - 1].2 = offset as u16;
            }
            *spans.get_mut(n)? = (key, offset as u16, input.len() as u16);
            n += 1;
            Some(())
        })?;
        let slots = &mut spans[..n];
        slots.sort_unstable_by_key(|s| s.0);
        let mut group = None;
        let mut pending = true;
        let append = |out: &mut Vec<u8>| {
            out.extend_from_slice(b"PGZ");
            out.extend_from_slice(program.as_bytes());
            out.push(0);
        };
        for &(key, a, b) in slots.iter() {
            let tag = input.get(usize::from(a)..usize::from(b))?;
            let (head, payload) = tag.split_first_chunk::<3>()?;
            if pending && key > PG {
                append(out);
                pending = false;
            }
            if key == RG {
                group = Some(out.len() + 3..out.len() + tag.len() - 1);
            }
            match head[2] {
                b'Z' | b'A' | b'c' => out.extend_from_slice(tag),
                b'B' if matches!(payload.first(), Some(b'c' | b'C')) => {
                    out.extend_from_slice(tag);
                }
                // Non-finite floats use the regular codec and its NaN rules.
                b'f' if f32::from_le_bytes(payload.try_into().ok()?).is_finite() => {
                    out.extend_from_slice(tag);
                }
                kind @ (b'C' | b's' | b'S' | b'i' | b'I') => {
                    // Reuse the encoder's integer-width policy. The low bytes
                    // of a little-endian integer survive signed narrowing.
                    let value = Bytes(payload).scalar(kind).ok()?;
                    let wire = Self::getTagValueType(&value).ok()?;
                    let width = match wire {
                        'c' | 'C' => 1,
                        's' | 'S' => 2,
                        'i' | 'I' => 4,
                        _ => return None,
                    };
                    out.extend_from_slice(&[head[0], head[1], wire as u8]);
                    out.extend_from_slice(payload.get(..width)?);
                }
                _ => return None,
            }
        }
        if pending {
            append(out);
        }
        Some(group)
    }

    // Equivalence: EQH-TAG-EDITS
    fn merge_scalars<const GROUP: bool>(
        input: &[u8],
        mut edits: &[(i16, Option<&str>)],
        out: &mut Vec<u8>,
        mate_quality: Option<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        let mut group = None;
        let mut count = 0;
        let append = |out: &mut Vec<u8>, (key, text): (i16, Option<&str>)| {
            if let Some(q) = mate_quality.filter(|_| key == i16::from_le_bytes(*b"MQ")) {
                out.extend_from_slice(&[b'M', b'Q', if q < 128 { b'c' } else { b'C' }, q]);
                return;
            }
            if let Some(text) = text {
                out.extend_from_slice(&key.to_le_bytes());
                out.push(b'Z');
                out.extend_from_slice(text.as_bytes());
                out.push(0);
            }
        };
        let mut tags = Bytes(input);
        let mut last = None;
        while !tags.0.is_empty() {
            let [a, b, kind] = tags.fixed::<3>().ok()?;
            let key = i16::from_le_bytes([a, b]);
            if last.is_some_and(|v| v >= key) || [a, b] == *b"CG" {
                return None;
            }
            last = Some(key);
            if GROUP {
                count += 1;
                if count > 16 || ([a, b] == *b"RG" && kind != b'Z') {
                    return None;
                }
            }
            while let Some(&edit) = edits.first() {
                if edit.0 == key && mate_quality.is_none() {
                    return None;
                }
                if edit.0 > key {
                    break;
                }
                append(out, edit);
                edits = &edits[1..];
            }
            if mate_quality.is_some() && ([a, b] == *b"MC" || [a, b] == *b"MQ") {
                match kind {
                    b'Z' => tags.stringBytes().ok()?,
                    b'c' | b'C' => tags.take(1).ok()?,
                    _ => return None,
                };
                continue;
            }
            match kind {
                b'Z' => {
                    let text = tags.stringBytes().ok()?;
                    if !text.is_ascii() {
                        return None;
                    }
                    out.extend_from_slice(&[a, b, kind]);
                    if GROUP && [a, b] == *b"RG" {
                        group = Some(out.len()..out.len() + text.len());
                    }
                    out.extend_from_slice(text);
                    out.push(0);
                }
                b'c' | b'C' => {
                    let value = tags.byte().ok()?;
                    let enc = if kind == b'C' && value < 128 {
                        b'c'
                    } else {
                        kind
                    };
                    out.extend_from_slice(&[a, b, enc, value]);
                }
                _ => return None,
            }
        }
        for &edit in edits {
            append(out, edit)
        }
        Some(group)
    }

    // Equivalence: EQH-READ-END-PROJECTION
    // Only use the view for complete scalar lists with distinct keys.
    // Repeated keys can detach a suffix of the list in HTSJDK. Large,
    // malformed, CG and array-bearing records use the ordinary decoder.
    pub(super) fn scalar_ids(input: &[u8]) -> Option<(Option<&str>, Option<&str>)> {
        Self::scan_scalars(input, |_, _, _| Some(()))
    }

    // Equivalence: EQH-QUALITY-PROJECTION
    // An absent MQ is valid. The outer option selects the checked fallback.
    pub(super) fn scalar_mate_quality(input: &[u8]) -> Option<Option<i32>> {
        let mut quality = None;
        Self::scan_scalars(input, |tag, kind, value| {
            if !matches!(kind, b'Z' | b'c' | b'C') {
                return None;
            }
            match &tag {
                b"XN" | b"SA" | b"OQ" => return None,
                b"MQ" => {
                    let byte = *value.first()?;
                    quality = Some(match kind {
                        b'c' => i32::from(byte as i8),
                        b'C' => i32::from(byte),
                        _ => return None,
                    });
                }
                _ => {}
            }
            Some(())
        })?;
        Some(quality)
    }

    // Reuse the complete scalar check for CG, repeats, type and boundaries.
    // Limit this shortcut to ordinary SAM keys and printable text.
    pub(super) fn scalar_tags_absent(input: &[u8], keys: &[i16]) -> bool {
        let valid = |[a, b]: [u8; 2]| a.is_ascii_alphabetic() && b.is_ascii_alphanumeric();
        if !keys.iter().all(|key| valid(key.to_le_bytes())) {
            return false;
        }
        // Most short records have only scalars. A long table may contain
        // arrays. Prove its full layout before skipping either getter.
        if input.len() > 256 {
            return Self::scan_ascii_tags(input, 0, |key, _, _| {
                (!keys.contains(&key)).then_some(())
            })
            .is_some();
        }
        Self::scan_scalars(input, |tag, kind, value| {
            if !valid(tag) || keys.contains(&i16::from_le_bytes(tag)) {
                return None;
            }
            match kind {
                b'A' if !value[0].is_ascii_graphic() => None,
                // Wrapping subtraction maps exactly printable ASCII to 0..=94.
                // Use a reduction so long values can be checked a vector at a time.
                b'Z' => {
                    let max = value
                        .iter()
                        .map(|&c| c.wrapping_sub(b' '))
                        .max()
                        .unwrap_or(0);
                    (max <= b'~' - b' ').then_some(())
                }
                _ => Some(()),
            }
        })
        .is_some()
    }

    /// Borrow MC, MQ and NH only when all tags can be scanned without side effects.
    pub(super) fn alignment_fields(
        input: &[u8],
    ) -> Option<(Option<i32>, Option<&str>, Option<i32>)> {
        let (mut quality, mut cigar, mut hits) = (None, None, None);
        Self::scan_scalars(input, |key, kind, bytes| {
            if key == *b"MC" {
                if kind != b'Z' || !bytes.is_ascii() {
                    return None;
                }
                cigar = Some(std::str::from_utf8(bytes).ok()?);
            } else if key == *b"MQ" || key == *b"NH" {
                let value = match kind {
                    b'c' => i32::from(bytes[0] as i8),
                    b'C' => i32::from(bytes[0]),
                    b's' => i32::from(i16::from_le_bytes(bytes.try_into().ok()?)),
                    b'S' => i32::from(u16::from_le_bytes(bytes.try_into().ok()?)),
                    b'i' => i32::from_le_bytes(bytes.try_into().ok()?),
                    b'I' => i32::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()?,
                    _ => return None,
                };
                if key == *b"MQ" {
                    quality = Some(value);
                } else {
                    hits = Some(value);
                }
            }
            Some(())
        })?;
        Some((quality, cigar, hits))
    }

    #[inline]
    fn scan_scalars<'a>(
        mut input: &'a [u8],
        mut visit: impl FnMut([u8; 2], u8, &'a [u8]) -> Option<()>,
    ) -> Option<(Option<&'a str>, Option<&'a str>)> {
        let mut seen = [0u16; 16];
        let mut occupied = 0u64;
        let (mut group, mut program) = (None, None);
        for i in 0..seen.len() {
            if input.is_empty() {
                break;
            }
            // No diagnostics are emitted on this optional fast path. Let the
            // full decoder report short fields and unterminated strings.
            let (&[a, b, kind], payload) = input.split_first_chunk::<3>()?;
            let key = u16::from_le_bytes([a, b]);
            let slot = 1u64 << ((a ^ b.wrapping_shl(3)) & 63);
            if [a, b] == *b"CG" || (occupied & slot != 0 && seen[..i].contains(&key)) {
                return None;
            }
            occupied |= slot;
            seen[i] = key;
            if kind == b'Z' {
                let end = memchr::memchr(0, payload)?;
                input = &payload[end + 1..];
                visit([a, b], kind, &payload[..end])?;
                if matches!([a, b], [b'R' | b'P', b'G']) {
                    let text = &payload[..end];
                    if !text.is_ascii() {
                        return None;
                    }
                    let value = Some(std::str::from_utf8(text).ok()?);
                    if a == b'R' {
                        group = value;
                    } else {
                        program = value;
                    }
                }
            } else {
                if [a, b] == *b"RG" || [a, b] == *b"PG" {
                    return None;
                }
                let size = match kind {
                    b'A' | b'c' | b'C' => 1,
                    b's' | b'S' => 2,
                    b'i' | b'I' | b'f' => 4,
                    _ => return None,
                };
                input = payload.get(size..)?;
                visit([a, b], kind, &payload[..size])?;
            }
        }
        input.is_empty().then_some((group, program))
    }

    // Validate the entire table, including the suffix after all requested tags.
    // Duplicate tags can detach a tail in the checked decoder. An ambiguous
    // table must always fall back, even when the duplicate is unrelated.
    pub(super) fn ascii_tags<const N: usize>(input: &[u8], keys: [i16; N]) -> Option<[&[u8]; N]> {
        if !(1..=8).contains(&N) {
            return None;
        }
        let mut values = [&[][..]; N];
        let mut found = 0u16;
        Self::scan_ascii_tags(input, 0, |key, text, _| {
            if let Some(text) = text {
                for (j, &want) in keys.iter().enumerate() {
                    if key == want {
                        values[j] = text;
                        found |= 1u16 << j;
                    }
                }
            }
            Some(())
        })?;
        (found == (1u16 << N) - 1).then_some(values)
    }

    /// RG and PG of a block with up to 32 tags, which can have arrays, but only printable text.
    /// `width` is a guess at the length of long texts.
    pub(super) fn table_ids(input: &[u8], width: usize) -> Option<(Option<&str>, Option<&str>)> {
        let (mut group, mut program) = (None, None);
        Self::scan_ascii_tags(input, width, |key, text, _| {
            match &key.to_le_bytes() {
                b"RG" => group = Some(std::str::from_utf8(text?).ok()?),
                b"PG" => program = Some(std::str::from_utf8(text?).ok()?),
                _ => {}
            }
            Some(())
        })?;
        Some((group, program))
    }

    // Equivalence: EQH-READ-END-PROJECTION
    pub(super) fn scan_ascii_tags<'a>(
        input: &'a [u8],
        preferred_width: usize,
        mut visit: impl FnMut(i16, Option<&'a [u8]>, usize) -> Option<()>,
    ) -> Option<()> {
        // A SAM key starts with one of 52 letters and ends with one of
        // 62 alphanumerics. One word per first character makes duplicate
        // detection exact without rescanning earlier keys after collisions.
        const CODE: [u8; 256] = {
            let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
            let mut map = [u8::MAX; 256];
            let mut i = 0;
            while i < letters.len() {
                map[letters[i] as usize] = i as u8;
                i += 1;
            }
            map
        };
        let mut seen = [0u64; 52];
        let mut bytes = Bytes(input);
        for _ in 0..32 {
            if bytes.0.is_empty() {
                break;
            }
            let start = input.len() - bytes.0.len();
            let [a, b, kind] = bytes.fixed::<3>().ok()?;
            let key = i16::from_le_bytes([a, b]);
            let row = seen.get_mut(usize::from(CODE[usize::from(a)]))?;
            let slot = 1u64.checked_shl(u32::from(CODE[usize::from(b)]))?;
            if *row & slot != 0
                || [a, b] == *b"CG"
                || (kind != b'Z' && matches!([a, b], [b'R' | b'P', b'G']))
            {
                return None;
            }
            *row |= slot;
            let mut string = None;
            match kind {
                b'Z' => {
                    // Lower bytes that are printable never carry or borrow.
                    // As a result the first non-printable byte in input order
                    // always sets its high bit, independently of later bytes.
                    let invalid = |word: &[u8; 8]| {
                        let x = u64::from_le_bytes(*word);
                        (x | x.wrapping_sub(0x2020_2020_2020_2020)
                            | x.wrapping_add(0x0101_0101_0101_0101))
                            & 0x8080_8080_8080_8080
                    };
                    let printable = |s: &[u8]| {
                        let Some(last) = s.last_chunk::<8>() else {
                            return s.iter().all(|&c| (b' '..=b'~').contains(&c));
                        };
                        let mut bad = invalid(last);
                        // Overlap the last word to cover a partial block.
                        for block in s[..s.len() - 1].as_chunks::<8>().0 {
                            bad |= invalid(block);
                        }
                        bad == 0
                    };
                    let scan = |s: &[u8]| -> Option<usize> {
                        let (words, tail) = s.as_chunks::<8>();
                        for (i, word) in words.iter().enumerate() {
                            let bad = invalid(word);
                            if bad != 0 {
                                let lane = (bad.trailing_zeros() / 8) as usize;
                                return (word[lane] == 0).then_some(i * 8 + lane);
                            }
                        }
                        let lane = tail.iter().position(|&c| !(b' '..=b'~').contains(&c))?;
                        (tail[lane] == 0).then_some(words.len() * 8 + lane)
                    };
                    // Even for unrelated lengths, find the first terminator
                    // and verify the text in the same pass. A printable slice
                    // at the preferred width cannot contain an earlier NUL.
                    let n = if (1..=4096).contains(&preferred_width)
                        && bytes.0.get(preferred_width) == Some(&0)
                        && printable(&bytes.0[..preferred_width])
                    {
                        preferred_width
                    } else {
                        scan(bytes.0)?
                    };
                    string = Some(&bytes.take(n + 1).ok()?[..n]);
                }
                b'B' => {
                    let (kind, _) = bytes.array_bytes().ok()?;
                    if !matches!(kind, b'c' | b'C' | b's' | b'S' | b'i' | b'I' | b'f') {
                        return None;
                    }
                }
                b'A' if bytes.byte().ok()?.is_ascii_graphic() => {}
                b'c' | b'C' => {
                    bytes.take(1).ok()?;
                }
                b's' | b'S' => {
                    bytes.take(2).ok()?;
                }
                b'i' | b'I' | b'f' => {
                    bytes.take(4).ok()?;
                }
                _ => return None,
            }
            visit(key, string, start)?;
        }
        bytes.0.is_empty().then_some(())
    }

    // Equivalence: EQH-DEFERRED-FIELDS
    // Check the same field boundaries as readTags without allocating a list
    // for an alignment that an interval filter may immediately discard.
    // Return false for every case requiring the full decoder.
    pub(super) fn complete_tags(input: &[u8], arrays: bool) -> bool {
        let mut bytes = Bytes(input);
        while !bytes.0.is_empty() {
            let Ok([a, b, kind]) = bytes.fixed::<3>() else {
                return false;
            };
            if [a, b] == *b"CG" {
                return false;
            }
            let valid = match kind {
                b'B' if arrays => bytes.array_bytes().is_ok(),
                b'Z' => bytes.stringBytes().is_ok(),
                b'A' | b'c' | b'C' => bytes.take(1).is_ok(),
                b's' | b'S' => bytes.take(2).is_ok(),
                b'i' | b'I' | b'f' => bytes.take(4).is_ok(),
                _ => false,
            };
            if !valid {
                return false;
            }
        }
        true
    }
    /// All unsigned scalar values decoded from four bytes fit into a u32, so
    /// the Java range check cannot emit a validation warning.
    pub fn readTags(
        input: &[u8],
        offset: i32,
        length: i32,
        _policy: ValidationStringency,
    ) -> Result<Option<Node>, Error> {
        let start = usize::try_from(offset).map_err(|_| Error::IndexOutOfBounds)?;
        let length = usize::try_from(length).map_err(|_| Error::IndexOutOfBounds)?;
        let mut bytes = Bytes(
            input
                .get(start..start + length)
                .ok_or(Error::IndexOutOfBounds)?,
        );
        if bytes.0.is_empty() {
            return Ok(None);
        }
        // A BAM writer normally emits tags in binary tag order. Link these
        // directly, without staging or moving the decoded values in a Vec.
        let mut first = bytes.node()?;
        let mut last = &mut first;
        while !bytes.0.is_empty() {
            let node = bytes.node()?;
            if node.tag() <= last.tag() {
                // Small tag blocks are common. Keep their existing nodes
                // instead of taking the prefix apart and allocating it again.
                if length <= 256 {
                    let tail = last.tag();
                    return Self::insertRemaining(first, tail, node, bytes);
                }
                return Self::unordered(first, node, bytes);
            }
            last = last.append(node);
        }
        Ok(Some(first))
    }

    // The byte limit bounds the number of linear insertions. Use the
    // existing binary search path for larger unordered blocks.
    fn insertRemaining(
        mut head: Node,
        mut tail: i16,
        mut node: Node,
        mut bytes: Bytes<'_>,
    ) -> Result<Option<Node>, Error> {
        let mut detached = false;
        loop {
            let tag = node.tag();
            // An equal tail is replaced in the list. HTSJDK keeps the
            // discarded tail as its append target, so later appends to it
            // remain unreachable. Decode them anyway to retain errors.
            if tag <= tail || !detached {
                head.insert(node)
                    .expect("a freshly decoded tag has no successor");
            }
            detached |= tag == tail;
            tail = tail.max(tag);
            if bytes.0.is_empty() {
                return Ok(Some(head));
            }
            node = bytes.node()?;
        }
    }

    fn unordered(mut first: Node, next: Node, mut bytes: Bytes<'_>) -> Result<Option<Node>, Error> {
        let mut nodes = Vec::new();
        while let Some(rest) = first.takeNext() {
            nodes.push(first);
            first = rest;
        }
        let mut tail = first.tag();
        nodes.push(first);
        let mut detached = false;
        let mut node = next;
        loop {
            let tag = node.tag();
            if tag > tail {
                if !detached {
                    nodes.push(node);
                }
                tail = tag;
            } else {
                // Java replaces an equal tail through head.insert but keeps
                // the old tail reference. Later appends to it are unreachable.
                if tail == tag {
                    detached = true;
                }
                match nodes.binary_search_by_key(&tag, Node::tag) {
                    Ok(i) => nodes[i] = node,
                    Err(i) => nodes.insert(i, node),
                }
            }
            if bytes.0.is_empty() {
                break;
            }
            node = bytes.node()?;
        }
        Ok(nodes
            .into_iter()
            .rev()
            .fold(None, |next, n| Some(n.prepend(next))))
    }
}

// Equivalence: EQH-PACKED-TAGS
/// A small index of distinct, immutable scalars. Offsets point to the key,
/// so a lookup can use the very same node decoder as readTags. No array
/// (including H), CG callback or duplicate-tail replacement is possible.
#[derive(Clone, Debug, Default)]
pub(super) struct ScalarTags {
    keys: [i16; 16],
    starts: [u16; 16],
    len: u8,
    /// The keys ascend, as in the files of most writers.
    sorted: bool,
    single: std::sync::OnceLock<Node>,
}

/// `TextTagCodec.encode` for the bytes of a scalar tag that `skim` has accepted.
fn append_scalar(text: &mut Vec<u8>, field: &[u8]) -> bool {
    let &[a, b, kind, ref value @ ..] = field else {
        return false;
    };
    if !a.is_ascii() || !b.is_ascii() {
        return false;
    }
    let number = match (kind, value) {
        (b'Z', [value @ .., 0]) => {
            text.extend_from_slice(&[b'\t', a, b, b':', b'Z', b':']);
            text.extend_from_slice(value);
            return true;
        }
        (b'A', &[c]) if c.is_ascii() => {
            text.extend_from_slice(&[b'\t', a, b, b':', b'A', b':', c]);
            return true;
        }
        (b'c', &[a]) => i64::from(a as i8),
        (b'C', &[a]) => i64::from(a),
        (b's', &[a, b]) => i64::from(i16::from_le_bytes([a, b])),
        (b'S', &[a, b]) => i64::from(u16::from_le_bytes([a, b])),
        (b'i', &[a, b, c, d]) => i64::from(i32::from_le_bytes([a, b, c, d])),
        (b'I', &[a, b, c, d]) => i64::from(u32::from_le_bytes([a, b, c, d])),
        _ => return false,
    };
    text.extend_from_slice(&[b'\t', a, b, b':', b'i', b':']);
    StringUtil::append_number(text, number);
    true
}

impl ScalarTags {
    // Equivalence: EQH-PACKED-TAGS
    /// Success proves that readTags succeeds and finds the same RG string
    /// (or no RG). Every other case goes back to readTags at the call site.
    pub(super) fn skim(input: &[u8]) -> Option<Self> {
        i32::try_from(input.len()).ok()?;
        let mut tags = Self {
            sorted: true,
            ..Self::default()
        };
        let mut bytes = Bytes(input);
        while !bytes.0.is_empty() {
            let i = usize::from(tags.len);
            *tags.starts.get_mut(i)? = u16::try_from(input.len() - bytes.0.len()).ok()?;
            let [a, b, kind] = bytes.fixed::<3>().ok()?;
            let key = i16::from_le_bytes([a, b]);
            if [a, b] == *b"CG"
                || ([a, b] == *b"RG" && kind != b'Z')
                || tags.keys[..i].contains(&key)
            {
                return None;
            }
            tags.sorted &= i == 0 || tags.keys[i - 1] < key;
            tags.keys[i] = key;
            tags.len += 1;
            let rest = match kind {
                b'Z' if bytes.stringBytes().ok()?.is_ascii() => 0,
                b'c' | b'C' | b'A' => 1,
                b's' | b'S' => 2,
                b'i' | b'I' => 4,
                _ => return None,
            };
            bytes.take(rest).ok()?;
        }
        Some(tags)
    }

    fn index(&self, tag: i16) -> Option<usize> {
        let keys = &self.keys[..usize::from(self.len)];
        if self.sorted {
            keys.binary_search(&tag).ok()
        } else {
            keys.iter().position(|&key| key == tag)
        }
    }

    fn field<'a>(&self, input: &'a [u8], i: usize) -> &'a [u8] {
        let start = usize::from(self.starts[i]);
        let end = if i + 1 == usize::from(self.len) {
            input.len()
        } else {
            usize::from(self.starts[i + 1])
        };
        &input[start..end]
    }

    pub(super) fn fields<'a>(&self, input: &'a [u8]) -> Vec<(i16, &'a [u8])> {
        let field = |i| (self.keys[i], self.field(input, i));
        (0..usize::from(self.len)).map(field).collect()
    }

    // Equivalence: EQH-CRAM-STAGING
    /// In readTags order, with its exact scalar decoder. Leave invalid tag
    /// names to the list path so name errors precede type derivation.
    pub(super) fn ordered_scalars<'a>(
        &'a self,
        input: &'a [u8],
    ) -> Option<impl ExactSizeIterator<Item = (i16, impl FnOnce() -> Value + 'a)> + 'a> {
        let len = usize::from(self.len);
        if self.keys[..len]
            .iter()
            .any(|&key| !(0..i16::MAX).contains(&key))
        {
            return None;
        }
        Some(self.order().into_iter().take(len).map(move |i| {
            let field = self.field(input, i);
            (self.keys[i], move || {
                Bytes(&field[3..]).scalar(field[2]).expect("checked scalar")
            })
        }))
    }

    /// Outer None requests the normal type diagnostic. Borrow Z values
    /// directly, including the empty string. The skim proved ASCII and NUL.
    pub(super) fn string<'a>(&self, input: &'a [u8], tag: i16) -> Option<Option<&'a str>> {
        let Some(i) = self.index(tag) else {
            return Some(None);
        };
        let field = self.field(input, i);
        if field[2] != b'Z' {
            return None;
        }
        Some(Some(std::str::from_utf8(&field[3..field.len() - 1]).ok()?))
    }

    /// The place of the text of a Z tag.
    fn text_range(&self, input: &[u8], tag: i16) -> Option<std::ops::Range<usize>> {
        let i = self.index(tag)?;
        let start = usize::from(self.starts[i]);
        let field = self.field(input, i);
        (field[2] == b'Z').then(|| start + 3..start + field.len() - 1)
    }

    // Equivalence: EQH-RECORD-TEXT
    /// Append a tab and the text of each tag in the order of the list of `readTags`. False, with
    /// `text` as before, if a name or a character is not ASCII.
    pub(super) fn append_text(&self, input: &[u8], text: &mut Vec<u8>) -> bool {
        let start = text.len();
        let order = self.order();
        let mut order = order[..usize::from(self.len)].iter();
        let done = order.all(|&i| append_scalar(text, self.field(input, i)));
        if !done {
            text.truncate(start);
        }
        done
    }

    /// The indexes of the tags with ascending keys, in the first `len` places.
    fn order(&self) -> [usize; 16] {
        let mut order = std::array::from_fn(|i| i);
        if !self.sorted {
            order[..usize::from(self.len)].sort_unstable_by_key(|&i| self.keys[i]);
        }
        order
    }

    /// Whether `find` has a value. It makes no node.
    pub(super) fn contains(&self, tag: i16) -> bool {
        self.index(tag).is_some()
    }

    // Equivalence: EQH-VALIDATION-BATCHES
    // The validator checks every tag for Long and keys outside the
    // ordinary range. Decode NM with the same scalar decoder as readTags.
    pub(super) fn validation_nm(&self, input: &[u8]) -> Option<Option<i32>> {
        let mut nm = None;
        for i in 0..usize::from(self.len) {
            let key = self.keys[i];
            let field = self.field(input, i);
            if !(0..i16::MAX).contains(&key) || (field[2] == b'I' && field[6] >= 128) {
                return None;
            }
            if key == i16::from_le_bytes(*b"NM") {
                let Value::Integer(value) = Bytes(&field[3..]).scalar(field[2]).ok()? else {
                    return None;
                };
                nm = Some(value);
            }
        }
        Some(nm)
    }

    pub(super) fn can_lookup(&self, tag: i16) -> bool {
        self.single.get().is_none_or(|node| node.tag() == tag)
    }

    /// One stable reference suffices for the common single-value query.
    /// On a second distinct hit, let the caller materialize the whole list.
    pub(super) fn find(&self, input: &[u8], tag: i16) -> Option<Option<&Node>> {
        let Some(i) = self.index(tag) else {
            return Some(None);
        };
        let node = self
            .single
            .get_or_init(|| Bytes(self.field(input, i)).node().expect("checked scalar"));
        (node.tag() == tag).then_some(Some(node))
    }

    // Equivalence: EQH-PACKED-EDITS
    /// Append these tags as `writeTag` writes their list: with ascending keys, and
    /// each integer in its smallest type. `edits` have ascending keys, too, and
    /// fields from `encode`; an empty field removes the tag. Return the index of
    /// the result, or None if that would not be a block for `skim`.
    pub(super) fn rewrite(
        &self,
        input: &[u8],
        edits: &[(i16, &[u8])],
        out: &mut Vec<u8>,
    ) -> Option<Self> {
        debug_assert!(out.is_empty() && edits.is_sorted_by(|a, b| a.0 < b.0));
        let mut tags = Self {
            sorted: true,
            ..Self::default()
        };
        let mut edits = edits.iter().copied().peekable();
        for &i in &self.order()[..usize::from(self.len)] {
            let key = self.keys[i];
            while let Some((new, field)) = edits.next_if(|edit| edit.0 < key) {
                tags.append(new, field, out)?;
            }
            match edits.next_if(|edit| edit.0 == key) {
                Some((_, field)) => tags.append(key, field, out)?,
                None => tags.append(key, self.field(input, i), out)?,
            }
        }
        for (new, field) in edits {
            tags.append(new, field, out)?;
        }
        Some(tags)
    }

    // Equivalence: EQH-PACKED-EDITS
    /// `rewrite` with one edit, for bytes that an earlier one has made. A field that is
    /// not empty comes from `encode`. False if nothing was changed.
    pub(super) fn replace(&mut self, bytes: &mut Vec<u8>, key: i16, field: &[u8]) -> bool {
        debug_assert!(self.sorted);
        let len = usize::from(self.len);
        let (i, old) = match self.keys[..len].binary_search(&key) {
            Ok(i) => (i, self.field(bytes, i).len()),
            Err(i) => (i, 0),
        };
        // The tags from `after` stay, and the first of them gets the place `next`.
        let after = i + usize::from(old > 0);
        let next = i + usize::from(!field.is_empty());
        let count = len - after + next;
        let size = bytes.len() - old + field.len();
        if count > self.keys.len() || u16::try_from(size).is_err() {
            return false;
        }
        let start = if i == len {
            bytes.len()
        } else {
            usize::from(self.starts[i])
        };
        // A new block of the exact size keeps the heap smaller than changes in place do.
        *bytes = [&bytes[..start], field, &bytes[start + old..]].concat();
        self.keys.copy_within(after..len, next);
        self.starts.copy_within(after..len, next);
        for place in &mut self.starts[next..count] {
            *place = (usize::from(*place) - old + field.len()) as u16;
        }
        if !field.is_empty() {
            self.keys[i] = key;
            self.starts[i] = start as u16;
        }
        self.len = count as u8;
        self.single = std::sync::OnceLock::new();
        true
    }

    fn append(&mut self, key: i16, field: &[u8], out: &mut Vec<u8>) -> Option<()> {
        let Some(kind) = field.get(2) else {
            return Some(());
        };
        let i = usize::from(self.len);
        *self.starts.get_mut(i)? = u16::try_from(out.len()).ok()?;
        self.keys[i] = key;
        self.len += 1;
        match kind {
            b'Z' | b'A' | b'c' => out.extend_from_slice(field),
            _ => {
                let value = Bytes(&field[3..]).scalar(*kind).ok()?;
                encode_integer(key, value.asInteger()?, out)?;
            }
        }
        Some(())
    }
}

// Equivalence: EQH-PACKED-EDITS
/// Append the field that `writeTag` writes for this value. None if a decoder would not
/// give back an equal value of the same class, or if `skim` leaves the value to the list.
pub(super) fn encode(key: i16, value: &Value, out: &mut Vec<u8>) -> Option<()> {
    match value {
        Value::Integer(n) => encode_integer(key, i64::from(*n), out),
        Value::String(text) if text.is_ascii() && !text.as_bytes().contains(&0) => {
            out.reserve(text.len() + 4);
            out.extend_from_slice(&key.to_le_bytes());
            out.push(b'Z');
            out.extend_from_slice(text.as_bytes());
            out.push(0);
            Some(())
        }
        _ => None,
    }
}

fn string_field(key: i16, text: &str) -> Vec<u8> {
    [&key.to_le_bytes(), &b"Z"[..], text.as_bytes(), b"\0"].concat()
}

fn encode_integer(key: i16, n: i64, out: &mut Vec<u8>) -> Option<()> {
    let bytes = (n as u32).to_le_bytes();
    let (kind, width) = match n {
        -0x80..=0x7f => (b'c', 1),
        0x80..=0xff => (b'C', 1),
        -0x8000..=0x7fff => (b's', 2),
        0x8000..=0xffff => (b'S', 2),
        -0x8000_0000..=0x7fff_ffff => (b'i', 4),
        0x8000_0000..=0xffff_ffff => (b'I', 4),
        _ => return None,
    };
    out.extend_from_slice(&key.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&bytes[..width]);
    Some(())
}

struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn node(&mut self) -> Result<Node, Error> {
        let tag = i16::from_le_bytes(self.fixed()?);
        let kind = self.byte()?;
        let entry = if kind == b'B' {
            self.array()?
        } else {
            TagValueAndUnsignedArrayFlag::signed(self.scalar(kind)?)
        };
        Ok(Node::decoded(tag, entry.value, entry.isUnsignedArray))
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (value, rest) = self.0.split_at_checked(n).ok_or(Error::BufferUnderflow)?;
        self.0 = rest;
        Ok(value)
    }
    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| Error::BufferUnderflow)
    }
    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    fn string(&mut self) -> Result<String, Error> {
        Ok(StringUtil::bytesToString(self.stringBytes()?))
    }
    fn stringBytes(&mut self) -> Result<&'a [u8], Error> {
        let n = memchr::memchr(0, self.0).ok_or_else(|| {
            Error::Format("Null-terminated string tag value is not null terminated.".to_owned())
        })?;
        Ok(&self.take(n + 1)?[..n])
    }
    fn scalar(&mut self, kind: u8) -> Result<Value, Error> {
        Ok(match kind {
            b'Z' => Value::String(self.string()?),
            b'A' => Value::Character(self.byte()? as i8 as u16),
            b'I' => {
                let n = u32::from_le_bytes(self.fixed()?);
                if n > i32::MAX as u32 {
                    Value::Long(i64::from(n))
                } else {
                    Value::Integer(n as i32)
                }
            }
            b'i' => Value::Integer(i32::from_le_bytes(self.fixed()?)),
            b's' => Value::Integer(i32::from(i16::from_le_bytes(self.fixed()?))),
            b'S' => Value::Integer(i32::from(u16::from_le_bytes(self.fixed()?))),
            b'c' => Value::Integer(i32::from(self.byte()? as i8)),
            b'C' => Value::Integer(i32::from(self.byte()?)),
            b'f' => Value::Float(f32::from_le_bytes(self.fixed()?)),
            b'H' => StringUtil::hexStringToBytes(&self.string()?)
                .map_err(Error::NumberFormat)?
                .into(),
            _ => {
                return Err(Error::Format(format!(
                    "Unrecognized tag type: {}",
                    as_char(kind)
                )))
            }
        })
    }
    fn array_bytes(&mut self) -> Result<(u8, &'a [u8]), Error> {
        let kind = self.byte()?;
        let count = i32::from_le_bytes(self.fixed()?);
        let width = match kind.to_ascii_lowercase() {
            b'c' => 1,
            b's' => 2,
            b'i' | b'f' => 4,
            _ => {
                return Err(Error::Format(format!(
                    "Unrecognized tag array type: {}",
                    as_char(kind)
                )))
            }
        };
        let n = usize::try_from(count).map_err(|_| Error::NegativeArraySize(count.to_string()))?;
        // HTSJDK makes the array before it reads the elements.
        if count >= i32::MAX - 1 {
            let whatever_the_heap = "Requested array size exceeds VM limit";
            return Err(Error::ArrayTooLarge(whatever_the_heap));
        }
        let size = n.checked_mul(width).ok_or(Error::BufferUnderflow)?;
        let bytes = self
            .take(size)
            .map_err(|e| match heap_limit::reserve(size) {
                Ok(_) => e,
                Err(_) => Error::ArrayTooLarge("Java heap space"),
            })?;
        Ok((kind, bytes))
    }
    fn array(&mut self) -> Result<TagValueAndUnsignedArrayFlag, Error> {
        let (kind, bytes) = self.array_bytes()?;
        let value = match kind.to_ascii_lowercase() {
            b'c' => Value::from(bytes.to_vec()),
            b's' => Value::from(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(i16::from_le_bytes)
                    .collect::<Vec<_>>(),
            ),
            b'i' => Value::from(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(i32::from_le_bytes)
                    .collect::<Vec<_>>(),
            ),
            b'f' => Value::from(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(f32::from_le_bytes)
                    .collect::<Vec<_>>(),
            ),
            _ => unreachable!("Unknown array type rejected above"),
        };
        Ok(TagValueAndUnsignedArrayFlag::new(
            value,
            kind.is_ascii_uppercase(),
        ))
    }
}
fn as_char(b: u8) -> char {
    char::from_u32(u32::from(b as i8 as u16)).unwrap_or(char::REPLACEMENT_CHARACTER)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RG: i16 = i16::from_le_bytes(*b"RG");

    struct Random(u32);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (self.0 >> 16) as usize % n
        }
        fn field(&mut self) -> Vec<u8> {
            const KEYS: [&[u8; 2]; 24] = [
                b"RG", b"RG", b"PG", b"NM", b"MD", b"AS", b"XS", b"OQ", b"MC", b"MQ", b"SA", b"XT",
                b"X0", b"X1", b"BC", b"UQ", b"RX", b"\xffZ", b"A\x80", b"MI", b"ZA", b"ZB", b"ZC",
                b"CG",
            ];
            const VALUES: [&[u8]; 19] = [
                b"Z\0",
                b"Zgroup\0",
                b"Z76M\0",
                b"c\x05",
                b"c\xfb",
                b"C\x05",
                b"C\xc8",
                b"s\x05\0",
                b"S\xff\xff",
                b"i\x05\0\0\0",
                b"i\xff\xff\xff\xff",
                b"I\x05\0\0\0",
                b"I\xff\xff\xff\xff",
                b"A+",
                b"A\xe9",
                b"f\0\0\x80\x3f",
                b"H1AE3\0",
                b"Z\xe9\0",
                b"BC\x02\0\0\0\x01\x02",
            ];
            // Mostly the tags that the index is made for.
            let keys = if self.below(20) == 0 { 24 } else { 23 };
            let key = KEYS[self.below(keys)];
            let values = if self.below(20) == 0 { 19 } else { 15 };
            let value = VALUES[self.below(values)];
            [key.as_slice(), value].concat()
        }
        fn block(&mut self) -> Vec<u8> {
            let most = if self.below(10) == 0 { 40 } else { 12 };
            let count = self.below(most);
            (0..count).flat_map(|_| self.field()).collect()
        }
    }

    /// Compare the index with the list, if there is one. Return whether there is.
    fn agrees(block: &[u8]) -> bool {
        let Some(index) = ScalarTags::skim(block) else {
            return false;
        };
        let list =
            BinaryTagCodec::readTags(block, 0, block.len() as i32, ValidationStringency::STRICT);
        let list = list.expect("the index accepts only what the decoder accepts");
        let nodes: Vec<_> = list.iter().flat_map(Node::iter).collect();
        assert_eq!(nodes.len(), usize::from(index.len), "{block:?}");
        let present = nodes.iter().map(|node| node.tag());
        for key in present.chain([RG, i16::from_le_bytes(*b"??"), i16::MIN, i16::MAX]) {
            let expected = list.as_ref().and_then(|head| head.find(key));
            // Only the first hit of an index is served without the list.
            let index = index.clone();
            assert!(index.can_lookup(key));
            assert_eq!(index.contains(key), expected.is_some(), "{block:?}");
            let hit = index.find(block, key).expect("the first look-up");
            assert_eq!(hit.map(Node::value), expected.map(Node::value), "{block:?}");
            assert_eq!(hit.map(Node::tag), expected.map(Node::tag));
            let text = match expected.map(Node::value) {
                None => Some(None),
                Some(Value::String(text)) => Some(Some(text.as_str())),
                Some(_) => None,
            };
            assert_eq!(index.string(block, key), text, "{block:?}");
        }
        assert!(
            index.string(block, RG).is_some(),
            "RG is a string or absent"
        );
        true
    }

    #[test]
    fn the_index_of_packed_tags_agrees_with_the_list() {
        let mut random = Random(1);
        let mut accepted = 0;
        for _ in 0..40_000 {
            let mut block = random.block();
            accepted += usize::from(agrees(&block));
            // Changed bytes and short blocks
            for _ in 0..2 {
                if !block.is_empty() {
                    let at = random.below(block.len());
                    if random.below(2) == 0 {
                        block[at] ^= 1 << random.below(8);
                    } else {
                        block.truncate(at);
                    }
                    agrees(&block);
                }
            }
        }
        assert!(accepted > 5000, "{accepted}");
    }

    #[test]
    fn unusual_tags_are_left_to_the_decoder() {
        let many = |n: u8| {
            (0..n)
                .flat_map(|i| [b'X', b'A' + i, b'c', i])
                .collect::<Vec<_>>()
        };
        assert!(agrees(&[]) && agrees(&many(16)) && agrees(b"RGZ\0NMC\x05MDZ76\0"));
        assert!(!agrees(&many(17)));
        let far = |n: usize| [b"XAZ".as_slice(), &vec![b'x'; n], b"\0NMc\x01"].concat();
        assert!(agrees(&far(65_531)) && !agrees(&far(65_532)));
        for block in [
            b"NMc\x01NMc\x01".as_slice(),
            b"CGc\x01",
            b"CGBI\x01\0\0\0\x10\0\0\0",
            b"RGc\x01",
            b"RGA+",
            b"RGH00\0",
            b"RGZ\xe9\0",
            b"XAf\0\0\x80\x3f",
            b"XAH1A\0",
            b"XABC\x01\0\0\0\x01",
            b"XAy\x01",
            b"XAZtext",
        ] {
            assert!(!agrees(block), "{block:?}");
        }
        // A cut is accepted only between two tags.
        let block = b"RGZid\0NMi\x01\0\0\0MDZ76\0ASs\x01\0XTA+";
        let ends = [0, 6, 13, 19, 24, 28];
        for n in 0..=block.len() {
            assert_eq!(agrees(&block[..n]), ends.contains(&n), "{n} bytes");
        }
    }

    #[test]
    fn a_single_edit_equals_the_general_one() {
        let mut random = Random(3);
        let (mut block, mut refused) = (Vec::new(), 0);
        let mut index = ScalarTags::skim(&block).unwrap();
        for i in 0..40_000 {
            let key = i16::from_le_bytes([b'A' + random.below(20) as u8, b'A']);
            let value = match random.below(9) {
                0..=2 => None,
                3 => Some(Value::from("x".repeat(random.below(9000)))),
                4 => Some(Value::from("")),
                _ => Some(Value::Integer((1 << random.below(20)) - 200)),
            };
            let mut field = Vec::new();
            if let Some(value) = value {
                encode(key, &value, &mut field).unwrap();
            }
            let mut out = Vec::new();
            let expected = index.rewrite(&block, &[(key, &field)], &mut out);
            let before = block.clone();
            if index.replace(&mut block, key, &field) {
                let expected = expected.unwrap();
                assert!(block == out, "edit {i}");
                assert_eq!(index.fields(&block), expected.fields(&out), "edit {i}");
            } else {
                assert!(block == before && (expected.is_none() || out.len() > 65_535));
                refused += 1;
            }
        }
        assert!((100..20_000).contains(&refused), "{refused}");
    }
}

#[cfg(test)]
mod program_span_tests {
    use super::BinaryTagCodec as Codec;

    #[test]
    fn single_program_staging_matches_the_general_edit_including_fallback() {
        let chunks: &[&[u8]] = &[
            b"MCZabc\0",
            b"MDZ\0",
            b"RGZgroup\0",
            b"RGZ\0",
            b"NMCA",
            b"MQc\x82",
            b"ASC\x80",
            b"XSc\x7f",
            b"PGZold\0",
            b"DTZLB\0",
            b"PGZ\0",
            b"CGZx\0",
            b"ZZZ\xff\0",
            b"RGc\x01",
            b"AAi\0\0\0\0",
            b"!!Zt\0",
            b"X",
            b"ABZno",
        ];
        let test = |input: &[u8]| {
            for pg in [
                "",
                "Z",
                "MarkDuplicates.1",
                "abcdefghijklmnopqrstuvwxyz0123456789",
            ] {
                let edits = [
                    (i16::from_le_bytes(*b"PG"), Some(pg)),
                    (i16::from_le_bytes(*b"DT"), None),
                ];
                let mut before = Vec::from(&b"prefix"[..]);
                let mut after = before.clone();
                let x = Codec::merge_scalars::<true>(input, &edits, &mut before, None);
                let y = Codec::stage_program(input, pg, &mut after);
                assert_eq!((x, before), (y, after), "{input:?}");
            }
        };
        test(&[]);
        for a in chunks {
            test(a);
            for b in chunks {
                for c in chunks {
                    test(&[*a, *b, *c].concat());
                }
            }
        }
        let mut ordered = Vec::new();
        for b in b'A'..=b'R' {
            ordered.extend_from_slice(&[b'A', b, b'C', b - b'A']);
            test(&ordered);
        }
        let mut whole = b"MCZ".to_vec();
        whole.extend(std::iter::repeat_n(b'a', 3976));
        whole.extend_from_slice(b"\0MDZ9\0RGZabc\0NMCA MQcAASC\x80XSc\0");
        whole.retain(|&b| b != b' ');
        for n in 0..=whole.len() {
            test(&whole[..n]);
        }
    }
}

#[cfg(test)]
mod wide_program_tests {
    use super::BinaryTagCodec as Codec;

    #[test]
    fn sort_mixed_tags_and_retain_the_group_slice() {
        let mut output = Vec::new();
        let input = b"ZZBc\x03\0\0\0\xff\0\x01RGZsample\0AAI\xff\0\0\0MDS\x7f\0";
        let group = Codec::stage_wide_program(input, 3, "next", &mut output)
            .unwrap()
            .unwrap();
        assert_eq!(
            output,
            b"AAC\xffMDc\x7fPGZnext\0RGZsample\0ZZBc\x03\0\0\0\xff\0\x01"
        );
        assert_eq!(&output[group], b"sample");
        for invalid in [
            &b"RGZ1\0RGZ2\0"[..],
            b"ZZBc\x01\0\0\0",
            b"RGc1",
            b"XAZ\xff\0",
            b"PGZ\0",
            b"DTZLB\0",
            b"CGBc\0\0\0\0",
            b"ZAi\0\0\0",
            b"ZAf\0\0\xc0\x7f",
        ] {
            output.clear();
            assert!(Codec::stage_wide_program(invalid, 1, "p", &mut output).is_none());
        }
    }
}

#[cfg(test)]
mod scalar_metric_tests {
    use super::BinaryTagCodec;

    #[test]
    fn byte_quality_keeps_signedness_and_absence() {
        let get = BinaryTagCodec::scalar_mate_quality;
        assert_eq!(get(b"MCZ151M\0PGZp\0"), Some(None));
        assert_eq!(get(b"MCZ151M\0MQc\xff"), Some(Some(-1)));
        assert_eq!(get(b"MCZ151M\0MQC\xff"), Some(Some(255)));
        assert_eq!(get(b"MCZ5M\0ZZZSAOQXN\0MQC\0"), Some(Some(0)));
    }

    #[test]
    fn metrics_filter_falls_back_without_changing_general_ids() {
        for tail in [
            b"MQi\x01\0\0\0".as_slice(),
            b"OQZq\0",
            b"SAZx\0",
            b"XNc\x01",
            b"MQZ60\0",
        ] {
            let bytes = [b"MCZ151M\0RGZrg\0".as_slice(), tail].concat();
            assert!(BinaryTagCodec::scalar_mate_quality(&bytes).is_none());
            assert_eq!(BinaryTagCodec::scalar_ids(&bytes), Some((Some("rg"), None)));
        }
        for tail in [
            b"MQC".as_slice(),
            b"MQC\x01MQc\x02",
            b"CGZx\0",
            b"RGZ\xff\0",
            b"PGc\x01",
            b"ZZZx",
            b"MCZ5M\0",
            b"ABC\x01A",
        ] {
            let bytes = [b"MCZ151M\0".as_slice(), tail].concat();
            assert!(BinaryTagCodec::scalar_mate_quality(&bytes).is_none());
            assert!(BinaryTagCodec::scalar_ids(&bytes).is_none());
        }
        let mut bytes = b"MCZ151M\0".to_vec();
        for i in 0..15 {
            bytes.extend([b'Z', b'A' + i, b'c', i]);
        }
        assert_eq!(BinaryTagCodec::scalar_mate_quality(&bytes), Some(None));
        bytes.extend(*b"ZZC\0");
        assert!(BinaryTagCodec::scalar_mate_quality(&bytes).is_none());
    }

    #[test]
    fn distinct_tags_sharing_a_slot_remain_eligible() {
        let bytes = b"MCZ151M\0AAC\x01AIC\x02MQC\x03";
        assert_eq!(BinaryTagCodec::scalar_mate_quality(bytes), Some(Some(3)));
        assert_eq!(BinaryTagCodec::scalar_ids(bytes), Some((None, None)));
        let duplicate = [bytes.as_slice(), b"AAC\x04"].concat();
        assert!(BinaryTagCodec::scalar_mate_quality(&duplicate).is_none());
        assert!(BinaryTagCodec::scalar_ids(&duplicate).is_none());
    }
}
