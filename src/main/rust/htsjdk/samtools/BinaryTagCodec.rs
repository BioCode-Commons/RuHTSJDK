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
    util::{AsciiWriter, BinaryCodec, StringUtil},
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
            Self::BufferUnderflow => "java.nio.BufferUnderflowException",
            Self::IndexOutOfBounds => "java.lang.IndexOutOfBoundsException",
            Self::Io(_) => "htsjdk.samtools.util.RuntimeIOException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::BufferUnderflow | Self::IndexOutOfBounds => None,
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

    // When strings are added, HTSJDK first decodes the entire tag list and
    // writes the linked list in signed binary key order. Even tags preceding
    // the insertion must be normalized (notably unsigned C below 128).
    // With no edits only canonicalize the original sequence of tags.
    // Sort only short lists of distinct keys carrying strings or bytes.
    // A repeated key, CG or any unusual representation stays on readTags.
    pub(super) fn insert_unordered_strings(
        input: &[u8],
        edits: &[(i16, &str)],
        out: &mut Vec<u8>,
    ) -> Option<()> {
        Self::canonical_tags(input, edits, out, false)
    }

    pub(super) fn canonical_trim_tags(input: &[u8], out: &mut Vec<u8>) -> Option<()> {
        Self::canonical_tags(input, &[], out, true)
    }

    fn canonical_tags(
        mut input: &[u8],
        edits: &[(i16, &str)],
        out: &mut Vec<u8>,
        trim: bool,
    ) -> Option<()> {
        // Sorted edits use empty slices as markers. Every original tag
        // includes at least the two key bytes, its type and one value byte.
        let mut tags = [(0i16, &[][..]); 18];
        let mut count = edits.len();
        if count > 2 {
            return None;
        }
        for (slot, &(key, _)) in tags.iter_mut().zip(edits) {
            slot.0 = key;
        }
        while !input.is_empty() {
            if count == 16 + edits.len() {
                return None;
            }
            let (&[a, b, kind], payload) = input.split_first_chunk::<3>()?;
            if !a.is_ascii_alphabetic() || !b.is_ascii_alphanumeric() || [a, b] == *b"CG" {
                return None;
            }
            if trim && ([a, b] == *b"BI" || [a, b] == *b"BD" ||
                ([a, b] == *b"RG" && kind != b'Z')) {
                return None;
            }
            let n = match kind {
                b'c' | b'C' => 4,
                b'Z' => {
                    let len = payload.iter().position(|&c| c == 0)?;
                    if !payload[..len].is_ascii() {
                        return None;
                    }
                    len + 4
                }
                _ => return None,
            };
            let key = i16::from_le_bytes([a, b]);
            let (tag, rest) = input.split_at_checked(n)?;
            let mut at = count;
            while at > 0 && tags[at - 1].0 > key {
                tags[at] = tags[at - 1];
                at -= 1;
            }
            if at > 0 && tags[at - 1].0 == key {
                return None;
            }
            tags[at] = (key, tag);
            count += 1;
            input = rest;
        }
        let mut values = edits.iter();
        for &(key, tag) in &tags[..count] {
            if tag.is_empty() {
                let &(expected, value) = values.next()?;
                if expected != key {
                    return None;
                }
                out.extend_from_slice(&key.to_le_bytes());
                out.push(b'Z');
                out.extend_from_slice(value.as_bytes());
                out.push(0);
            } else if tag[2] == b'C' && tag[3] < 128 {
                out.extend_from_slice(&[tag[0], tag[1], b'c', tag[3]]);
            } else {
                out.extend_from_slice(tag);
            }
        }
        Some(())
    }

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

    // The caller retained an immutable table that already passed the full
    // validation below, including duplicate keys. A run is just a hint.
    // Check every key and delimiter before returning the requested order.
    pub(super) fn sequence_tags<const N: usize>(
        input: &[u8],
        keys: [i16; N],
        start: u16,
        read_len: i32,
    ) -> Option<[&[u8]; N]> {
        if !(1..=8).contains(&N) {
            return None;
        }
        let width = usize::try_from(read_len).ok()?.checked_add(4)?;
        let bytes = input.get(usize::from(start)..)?.get(..width.checked_mul(4)?)?;
        let mut found = 0u16;
        let mut values = [&[][..]; N];
        for group in bytes.chunks_exact(width) {
            let ([a, b, kind], payload) = group.split_first_chunk::<3>()?;
            if *kind != b'Z' {
                return None;
            }
            let value = payload.strip_suffix(&[0])?;
            let key = i16::from_le_bytes([*a, *b]);
            for (j, &want) in keys.iter().enumerate() {
                if key == want {
                    values[j] = value;
                    found |= 1u16 << j;
                }
            }
        }
        (found == (1u16 << N) - 1).then_some(values)
    }

    // Validate the entire table, including the suffix after all requested tags.
    // Duplicate tags can detach a tail in the checked decoder. An ambiguous
    // table must always fall back, even when the duplicate is unrelated.
    pub(super) fn ascii_tags<const N: usize, const CHECKED: bool>(input: &[u8], keys: [i16; N]) -> Option<[&[u8]; N]> {
        if !(1..=8).contains(&N) {
            return None;
        }
        let mut values = [&[][..]; N];
        let mut found = 0u16;
        Self::scan_ascii_tags::<CHECKED>(input, |key, text, _| {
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

    pub(super) fn scan_ascii_tags<'a, const CHECKED: bool>(
        input: &'a [u8],
        mut visit: impl FnMut(i16, Option<&'a [u8]>, usize) -> Option<()>,
    ) -> Option<()> {
        let mut seen = [0i16; 32];
        let mut occupied = 0u64;
        let mut bytes = Bytes(input);
        for i in 0..seen.len() {
            if bytes.0.is_empty() {
                break;
            }
            let start = input.len() - bytes.0.len();
            let [a, b, kind] = bytes.fixed::<3>().ok()?;
            let key = i16::from_le_bytes([a, b]);
            // A final STRICT iterator already verified these exact bytes.
            // The checked path still bounds every slice and array length.
            if !CHECKED {
                let slot = 1u64 << ((a ^ b.wrapping_shl(3)) & 63);
                if !a.is_ascii_alphabetic()
                    || !b.is_ascii_alphanumeric()
                    || [a, b] == *b"CG"
                    || (occupied & slot != 0 && seen[..i].contains(&key))
                    || (kind != b'Z' && matches!([a, b], [b'R' | b'P', b'G']))
                {
                    return None;
                }
                occupied |= slot;
                seen[i] = key;
            }
            let mut string = None;
            match kind {
                b'Z' => {
                    let n = memchr::memchr(0, bytes.0)?;
                    let text = &bytes.take(n + 1).ok()?[..n];
                    if !CHECKED && text.iter().map(|&c| c.wrapping_sub(b' ')).max().unwrap_or(0) > b'~' - b' ' {
                        return None;
                    }
                    string = Some(text);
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

    // Only use the view for complete scalar lists with distinct keys.
    // Repeated keys can detach a suffix of the list in HTSJDK. Large,
    // malformed, CG and array-bearing records use the ordinary decoder.
    pub(super) fn scalar_ids(input: &[u8]) -> Option<(Option<&str>, Option<&str>)> {
        Self::scan_scalars(input, |_, _, _| Some(()))
    }

    // Reuse the complete scalar check for CG, repeats, type and boundaries.
    // Limit this shortcut to ordinary SAM keys and printable text.
    pub(super) fn scalar_tags_absent<const CHECKED: bool>(input: &[u8], keys: &[i16]) -> bool {
        let valid = |[a, b]: [u8; 2]| a.is_ascii_alphabetic() && b.is_ascii_alphanumeric();
        if !keys.iter().all(|key| valid(key.to_le_bytes())) {
            return false;
        }
        // Most short records have only scalars. A long table may contain
        // arrays. Prove its full layout before skipping either getter.
        if input.len() > 256 {
            return Self::scan_ascii_tags::<CHECKED>(input, |key, _, _| (!keys.contains(&key)).then_some(()))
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
                    let max = value.iter().map(|&c| c.wrapping_sub(b' ')).max().unwrap_or(0);
                    (max <= b'~' - b' ').then_some(())
                }
                _ => Some(()),
            }
        })
        .is_some()
    }

    /// Borrow MC, MQ and NH only when all tags can be scanned without side effects.
    pub(super) fn alignment_fields(input: &[u8]) -> Option<(Option<i32>, Option<&str>, Option<i32>)> {
        let (mut quality, mut cigar, mut hits) = (None, None, None);
        Self::scan_scalars(input, |key, kind, bytes| {
            if key == *b"MC" {
                if kind != b'Z' || !bytes.is_ascii() { return None; }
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
                if key == *b"MQ" {quality = Some(value);} else {hits = Some(value);}
            }
            Some(())
        })?;
        Some((quality,cigar,hits))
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

    // A consumed BAM record has no later observer of the lazy tag list.
    // Check the complete list before emitting its first byte; on a failed
    // check the ordinary decoder still owns the diagnostics and CG handling.
    pub(super) fn write_text_scalars<W: io::Write>(
        input: &[u8],
        out: &mut AsciiWriter<W>,
    ) -> io::Result<bool> {
        #[derive(Clone, Copy)]
        enum Scalar<'a> {
            Text(&'a [u8]),
            Number(i64),
        }
        let mut bytes = Bytes(input);
        let mut tags = [(0i16, Scalar::Text(&[])); 16];
        let mut len = 0;
        while !bytes.0.is_empty() {
            let Ok([a, b, kind]) = bytes.fixed::<3>() else {
                return Ok(false);
            };
            if len == tags.len()
                || !a.is_ascii_alphabetic()
                || !b.is_ascii_alphanumeric()
                || [a, b] == *b"CG"
            {
                return Ok(false);
            }
            let key = i16::from_le_bytes([a, b]);
            // The linked list is ordered by the signed binary tag, not by
            // its spelling in the input SAM/BAM. Repeated keys are special.
            let mut i = len;
            while i > 0 && tags[i - 1].0 > key {
                tags[i] = tags[i - 1];
                i -= 1;
            }
            if i > 0 && tags[i - 1].0 == key {
                return Ok(false);
            }
            let val = match kind {
                b'Z' => match bytes.stringBytes() {
                    Ok(text) if text.is_ascii() => Scalar::Text(text),
                    _ => return Ok(false),
                },
                b'c' | b'C' | b's' | b'S' | b'i' | b'I' => {
                    let Some(n) = bytes.scalar(kind).ok().and_then(|v| v.asInteger()) else {
                        return Ok(false);
                    };
                    Scalar::Number(n)
                }
                _ => return Ok(false),
            };
            tags[i] = (key, val);
            len += 1;
        }
        for &(key, value) in &tags[..len] {
            let [a, b] = key.to_le_bytes();
            match value {
                Scalar::Text(text) => {
                    out.write_field::<0>(&[9, a, b, b':', b'Z', b':'])?;
                    out.write_field::<0>(text)?;
                }
                Scalar::Number(n) => {
                    out.write_field::<0>(&[9, a, b, b':', b'i', b':'])?;
                    out.write_decimal(n)?;
                }
            }
        }
        Ok(true)
    }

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
        let n = self.0.iter().position(|&x| x == 0).ok_or_else(|| {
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
        let bytes = self.take(n.checked_mul(width).ok_or(Error::BufferUnderflow)?)?;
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
