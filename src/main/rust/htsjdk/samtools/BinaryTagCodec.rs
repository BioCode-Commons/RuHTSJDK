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
    SAMBinaryTagAndValue as Node, SAMTagArray, SAMTagValue as Value, TagValueAndUnsignedArrayFlag,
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

#[derive(Clone, Copy)]
enum Scalar<'a> {
    Text(&'a [u8]),
    Number(i64),
}

// Borrowed RG and PG values from the validated scalar tag block.
type ScalarIdentifiers<'a> = (Option<&'a [u8]>, Option<&'a [u8]>);

pub struct BinaryTagCodec<'w, 's> {
    output: &'w mut BinaryCodec<'s>,
}
impl<'w, 's> BinaryTagCodec<'w, 's> {
    pub fn new(output: &'w mut BinaryCodec<'s>) -> Self {
        Self { output }
    }

    pub(crate) fn getTagValueType(value: &Value) -> Result<char, Error> {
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
            Value::ByteArray(a) => {
                out.writeByte(if unsigned { b'C' } else { b'c' })?;
                if out.is_record_writer() {
                    // Preserve bulk writes on the internal buffered record path.
                    a.read(|values| {
                        out.writeInt(values.len() as i32)?;
                        out.writeBytes(values)
                    })?;
                } else {
                    Self::write_elements(out, a, |out, x| out.writeByte(x))?;
                }
            }
            Value::ShortArray(a) => {
                out.writeByte(if unsigned { b'S' } else { b's' })?;
                Self::write_elements(out, a, |out, x| out.writeShort(x))?;
            }
            Value::IntArray(a) => {
                out.writeByte(if unsigned { b'I' } else { b'i' })?;
                Self::write_elements(out, a, |out, x| out.writeInt(x))?;
            }
            Value::FloatArray(a) => {
                out.writeByte(b'f')?;
                Self::write_elements(out, a, |out, x| out.writeFloat(x))?;
            }
            _ => unreachable!("Integer values are handled above"),
        }
        Ok(())
    }

    fn write_elements<T: Copy>(
        out: &mut BinaryCodec<'s>,
        a: &SAMTagArray<T>,
        mut write: impl FnMut(&mut BinaryCodec<'s>, T) -> io::Result<()>,
    ) -> io::Result<()> {
        if out.is_record_writer() {
            return a.read(|values| {
                out.writeInt(values.len() as i32)?;
                for &value in values {
                    write(out, value)?;
                }
                Ok(())
            });
        }
        // Public OutputStream callbacks observe one element at a time. A
        // failed write leaves the preceding elements in the output, and a
        // callback may change a later element through a shared array view.
        // Release the read guard before invoking any such callback.
        let len = a.len();
        out.writeInt(len as i32)?;
        for i in 0..len {
            let value = a.get(i).expect("SAM tag arrays have fixed length");
            write(out, value)?;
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
        input: &[u8],
        edits: &[(i16, &str)],
        out: &mut Vec<u8>,
        trim: bool,
    ) -> Option<()> {
        Self::canonical_group::<false>(input, edits, out, trim).map(|_| ())
    }

    // In a final pass without a new PG, even removing an absent DT forces
    // the Java writer to sort keys and normalize integer widths. Preserve
    // any existing PG and return the RG range in the normalized table.
    pub(super) fn stage_without_dt(
        input: &[u8],
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        Self::canonical_group::<true>(input, &[], out, false)
    }

    fn canonical_group<const GROUP: bool>(
        input: &[u8],
        edits: &[(i16, &str)],
        out: &mut Vec<u8>,
        trim: bool,
    ) -> Option<Option<std::ops::Range<usize>>> {
        Self::canonical_group_impl::<GROUP, false>(input, edits, out, trim)
    }

    // Only the private Picard final pass opts in to printable XT:A.
    // Keep the ordinary tag editor and its success/fallback contract intact.
    pub(super) fn stage_xt_tags(
        input: &[u8],
        program: Option<&str>,
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        // In this BWA layout the only changes needed for Java tag order
        // are inserting PG before RG and moving BQ ahead of MQ and XT.
        // The quality reader ignores the contents of XA, MD and BQ. For
        // writing we must validate those strings before copying any data.
        if let Some((rg, am, _)) = Self::bwa_layout(input) {
            if input[8..rg].is_ascii() && input[am + 23..].is_ascii() {
                out.extend_from_slice(&input[..rg]);
                if let Some(pg) = program {
                    out.extend_from_slice(b"PGZ");
                    out.extend_from_slice(pg.as_bytes());
                    out.push(0);
                }
                let group = out.len() + 3..out.len() + (am - rg) - 1;
                out.extend_from_slice(&input[rg..am + 12]);
                out.extend_from_slice(&input[am + 20..]);
                out.extend_from_slice(&input[am + 12..am + 20]);
                return Some(Some(group));
            }
        }
        let edit = program.map(|value| (i16::from_le_bytes(*b"PG"), value));
        Self::canonical_group_impl::<true, true>(input, edit.as_slice(), out, false)
    }

    fn canonical_group_impl<const GROUP: bool, const XT: bool>(
        mut input: &[u8],
        edits: &[(i16, &str)],
        out: &mut Vec<u8>,
        trim: bool,
    ) -> Option<Option<std::ops::Range<usize>>> {
        let mut has_xt = false;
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
            if GROUP
                && ([a, b] == *b"DT" || (([a, b] == *b"RG" || [a, b] == *b"PG") && kind != b'Z'))
            {
                return None;
            }
            if trim && ([a, b] == *b"BI" || [a, b] == *b"BD" || ([a, b] == *b"RG" && kind != b'Z'))
            {
                return None;
            }
            let n = match kind {
                b'c' | b'C' => 4,
                b'A' if XT
                    && [a, b] == *b"XT"
                    && matches!(payload.first(), Some(b'U' | b'R' | b'M' | b'N')) =>
                {
                    has_xt = true;
                    4
                }
                b'Z' => {
                    let len = if GROUP {
                        memchr::memchr(0, payload)?
                    } else {
                        payload.iter().position(|&c| c == 0)?
                    };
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
        if XT && !has_xt {
            return None;
        }
        let mut group = None;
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
                if GROUP && key == i16::from_le_bytes(*b"RG") {
                    group = Some(out.len() + 3..out.len() + tag.len() - 1);
                }
                out.extend_from_slice(tag);
            }
        }
        Some(group)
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
        // Copy unchanged runs as a unit. If the table needs the general
        // edit path, restore even the partial scratch result it would return.
        let start = out.len();
        if let Some(group) = Self::edit_single_program::<false>(input, "", program, out) {
            return Some(group);
        }
        out.truncate(start);
        let edits = [
            (i16::from_le_bytes(*b"PG"), Some(program)),
            (i16::from_le_bytes(*b"DT"), None),
        ];
        Self::merge_scalars::<true>(input, &edits, out, None)
    }

    // For a private final writer, order bounded wire spans instead of
    // allocating a linked list and then converting its values back to BAM.
    // Only distinct printable keys without CG, PG or DT are eligible.
    pub(super) fn stage_wide_program(
        input: &[u8],
        read_len: usize,
        program: &str,
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        Self::stage_program_fields::<true>(input, read_len, program, out)
    }

    // Restrict program replacements to scalars to preserve array sharing.
    pub(super) fn stage_program_fields<const ARRAYS: bool>(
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
        Self::scan_ascii_tags::<false>(input, read_len, |key, _, offset| {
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
                b'B' if ARRAYS && matches!(payload.first(), Some(b'c' | b'C')) => {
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

    // Some BAM writers append PG to an otherwise ordered table. Ignore its
    // position when validating order, but require exactly one matching Z tag.
    // Copy canonical spans together, inserting PG at its Java short-key slot.
    pub(super) fn replace_program(
        input: &[u8],
        previous: &str,
        replacement: &str,
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        Self::edit_single_program::<true>(input, previous, replacement, out)
    }

    fn edit_single_program<const REPLACE: bool>(
        input: &[u8],
        previous: &str,
        replacement: &str,
        out: &mut Vec<u8>,
    ) -> Option<Option<std::ops::Range<usize>>> {
        const PG: i16 = i16::from_le_bytes(*b"PG");
        let push_program = |out: &mut Vec<u8>| {
            out.extend_from_slice(b"PGZ");
            out.extend_from_slice(replacement.as_bytes());
            out.push(0);
        };
        let mut tags = Bytes(input);
        let mut last = None;
        let mut found = false;
        let mut inserted = false;
        let mut start = 0;
        let mut group = None;
        let mut count = 0;
        while !tags.0.is_empty() {
            let pos = input.len() - tags.0.len();
            let [a, b, kind] = tags.fixed::<3>().ok()?;
            count += 1;
            if count > 16
                || !a.is_ascii_alphabetic()
                || !b.is_ascii_alphanumeric()
                || [a, b] == *b"CG"
                || [a, b] == *b"DT"
            {
                return None;
            }
            let key = i16::from_le_bytes([a, b]);
            if key == PG {
                if !REPLACE || found || kind != b'Z' || tags.program_text()? != previous.as_bytes()
                {
                    return None;
                }
                found = true;
                out.extend_from_slice(&input[start..pos]);
                start = input.len() - tags.0.len();
                continue;
            }
            if last.is_some_and(|v| v >= key) {
                return None;
            }
            last = Some(key);
            if !inserted && key > PG {
                out.extend_from_slice(&input[start..pos]);
                push_program(out);
                inserted = true;
                start = pos;
            }
            match kind {
                b'Z' => {
                    let text = tags.program_text()?;
                    if !text.is_ascii() {
                        return None;
                    }
                    if [a, b] == *b"RG" {
                        let offset = out.len() + (pos - start) + 3;
                        group = Some(offset..offset + text.len());
                    }
                }
                b'c' | b'C' if [a, b] != *b"RG" => {
                    let value = tags.byte().ok()?;
                    if kind == b'C' && value < 128 {
                        out.extend_from_slice(&input[start..pos + 2]);
                        out.push(b'c');
                        start = pos + 3;
                    }
                }
                _ => return None,
            }
        }
        if REPLACE && !found {
            return None;
        }
        out.extend_from_slice(&input[start..]);
        if !inserted {
            push_program(out);
        }
        Some(group)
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
                    let text = if GROUP {
                        tags.program_text()?
                    } else {
                        tags.stringBytes().ok()?
                    };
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
        let bytes = input
            .get(usize::from(start)..)?
            .get(..width.checked_mul(4)?)?;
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
    pub(super) fn ascii_tags<const N: usize, const CHECKED: bool>(
        input: &[u8],
        keys: [i16; N],
    ) -> Option<[&[u8]; N]> {
        if !(1..=8).contains(&N) {
            return None;
        }
        let mut values = [&[][..]; N];
        let mut found = 0u16;
        Self::scan_ascii_tags::<CHECKED>(input, 0, |key, text, _| {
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
            // A final STRICT iterator already verified these exact bytes.
            // The checked path still bounds every slice and array length.
            if !CHECKED {
                let row = seen.get_mut(usize::from(CODE[usize::from(a)]))?;
                let slot = 1u64.checked_shl(u32::from(CODE[usize::from(b)]))?;
                if *row & slot != 0
                    || [a, b] == *b"CG"
                    || (kind != b'Z' && matches!([a, b], [b'R' | b'P', b'G']))
                {
                    return None;
                }
                *row |= slot;
            }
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
                    let n = if CHECKED {
                        memchr::memchr(0, bytes.0)?
                    } else if (1..=4096).contains(&preferred_width)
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

    // Only use the view for complete scalar lists with distinct keys.
    // Repeated keys can detach a suffix of the list in HTSJDK. Large,
    // malformed, CG and array-bearing records use the ordinary decoder.
    pub(super) fn scalar_ids(input: &[u8]) -> Option<(Option<&str>, Option<&str>)> {
        Self::scan_scalars(input, |_, _, _| Some(()))
    }

    // A length visitor needs only the existence of the RG string. Still
    // scan the entire table and check both RG and PG for ASCII, including
    // after a matching key. Every ASCII byte sequence is valid UTF-8.
    #[inline]
    pub(super) fn checked_scalar_group(input: &[u8]) -> Option<bool> {
        let (group, _) = Self::scan_scalar_bytes::<true>(input, |_, _, _| Some(()))?;
        Some(group.is_some())
    }

    // Check the complete common BWA layout in order, including the optional
    // XA string. No duplicate or additional key can pass the final BQ check.
    // Other tag orders and integer widths use the general scalar visitor.
    #[inline]
    pub(super) fn bwa_quality_tags(input: &[u8]) -> Option<i32> {
        Self::bwa_layout(input).map(|(_, _, mq)| mq)
    }

    // Return the offsets of RG and AM and the signed mate mapping quality.
    #[inline]
    fn bwa_layout(input: &[u8]) -> Option<(usize, usize, i32)> {
        let (prefix, mut rest) = input.split_first_chunk::<8>()?;
        if &prefix[..3] != b"X0c" || &prefix[4..7] != b"X1c" {
            return None;
        }
        if let Some(xa) = rest.strip_prefix(b"XAZ") {
            rest = &xa[memchr::memchr(0, xa)? + 1..];
        }
        let md = rest.strip_prefix(b"MDZ")?;
        let group = md[memchr::memchr(0, md)? + 1..].strip_prefix(b"RGZ")?;
        let (end, ascii) = Self::nul_and_ascii(group)?;
        let (scalars, tail) = group[end + 1..].split_first_chunk::<23>()?;
        if !ascii
            || &scalars[..3] != b"AMc"
            || &scalars[4..7] != b"NMc"
            || &scalars[8..11] != b"SMc"
            || &scalars[12..15] != b"MQc"
            || &scalars[16..19] != b"XTA"
            || !matches!(scalars[19], b'U' | b'R' | b'M' | b'N')
            || &scalars[20..] != b"BQZ"
            || memchr::memchr(0, tail)? + 1 != tail.len()
        {
            return None;
        }
        let rg = input.len() - group.len() - 3;
        let am = input.len() - tail.len() - 23;
        Some((rg, am, i32::from(scalars[15] as i8)))
    }

    // Check both the type widths and the entire table, including any
    // suffix after PG. Unknown forms keep their usual decoding behavior.
    pub(super) fn plain_pair_tags(input: &[u8]) -> bool {
        Self::scan_ascii_tags::<false>(input, 0, |key, _, start| {
            if matches!(
                &key.to_le_bytes(),
                b"MC" | b"MQ" | b"RG" | b"SA" | b"XN" | b"OQ"
            ) {
                return None;
            }
            matches!(
                *input.get(start + 2)?,
                b'Z' | b'A' | b'c' | b'C' | b's' | b'S' | b'i' | b'I'
            )
            .then_some(())
        })
        .is_some()
    }

    // An absent MQ is valid. The outer option selects the checked fallback.
    pub(super) fn scalar_mate_quality(input: &[u8]) -> Option<Option<i32>> {
        Self::scan_mate_quality::<false>(input)
    }

    pub(super) fn scan_mate_quality<const ALLOW_XT: bool>(input: &[u8]) -> Option<Option<i32>> {
        if ALLOW_XT {
            if let Some(q) = Self::bwa_quality_tags(input) {
                return Some(Some(q));
            }
        }
        let mut quality = None;
        Self::scan_scalars(input, |tag, kind, value| {
            // A BWA XT character is immaterial to quality-only scans.
            // Preserve the MC-first probe used by pending_mate_metrics.
            if !matches!(kind, b'Z' | b'c' | b'C')
                && !(ALLOW_XT
                    && tag == *b"XT"
                    && kind == b'A'
                    && matches!(value, [b'U' | b'R' | b'M' | b'N'])
                    && !input.starts_with(b"MCZ"))
            {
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
    pub(super) fn scalar_tags_absent<const CHECKED: bool>(input: &[u8], keys: &[i16]) -> bool {
        let valid = |[a, b]: [u8; 2]| a.is_ascii_alphabetic() && b.is_ascii_alphanumeric();
        if !keys.iter().all(|key| valid(key.to_le_bytes())) {
            return false;
        }
        // Most short records have only scalars. A long table may contain
        // arrays. Prove its full layout before skipping either getter.
        if input.len() > 256 {
            return Self::scan_ascii_tags::<CHECKED>(input, 0, |key, _, _| {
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
        input: &'a [u8],
        visit: impl FnMut([u8; 2], u8, &'a [u8]) -> Option<()>,
    ) -> Option<(Option<&'a str>, Option<&'a str>)> {
        let (group, program) = Self::scan_scalar_bytes::<false>(input, visit)?;
        Some((
            group.map(std::str::from_utf8).transpose().ok()?,
            program.map(std::str::from_utf8).transpose().ok()?,
        ))
    }

    // Locate the first NUL and check only the bytes preceding it for ASCII.
    // Keep looking for the terminator even after a non-ASCII byte so that
    // the parser still distinguishes an unterminated value from a bad ID.
    #[inline]
    fn nul_and_ascii(input: &[u8]) -> Option<(usize, bool)> {
        const ONES: u64 = 0x0101_0101_0101_0101;
        const HIGH: u64 = 0x8080_8080_8080_8080;
        let mut seen = 0u64;
        let mut tail = input;
        while let Some((bytes, rest)) = tail.split_first_chunk::<8>() {
            // Little endian places the earliest byte in the low bits.
            // A borrow can mark a later 0x01 too, but never a byte before
            // the first zero. Only the least significant mark is used.
            let word = u64::from_le_bytes(*bytes);
            let zeros = word.wrapping_sub(ONES) & !word & HIGH;
            if zeros != 0 {
                let index = (zeros.trailing_zeros() / 8) as usize;
                let prefix = word & ((1u64 << (8 * index)) - 1);
                return Some((
                    input.len() - tail.len() + index,
                    (seen | prefix) & HIGH == 0,
                ));
            }
            seen |= word;
            tail = rest;
        }
        for (i, &byte) in tail.iter().enumerate() {
            if byte == 0 {
                return Some((input.len() - tail.len() + i, seen & HIGH == 0));
            }
            seen |= u64::from(byte);
        }
        None
    }

    #[inline]
    fn scan_scalar_bytes<'a, const FUSED_ID: bool>(
        mut input: &'a [u8],
        mut visit: impl FnMut([u8; 2], u8, &'a [u8]) -> Option<()>,
    ) -> Option<ScalarIdentifiers<'a>> {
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
                let identifier = matches!([a, b], [b'R' | b'P', b'G']);
                let (end, ascii) = if FUSED_ID && identifier {
                    Self::nul_and_ascii(payload)?
                } else {
                    (memchr::memchr(0, payload)?, true)
                };
                input = &payload[end + 1..];
                visit([a, b], kind, &payload[..end])?;
                if identifier {
                    let text = &payload[..end];
                    let valid = if FUSED_ID { ascii } else { text.is_ascii() };
                    if !valid {
                        return None;
                    }
                    if a == b'R' {
                        group = Some(text);
                    } else {
                        program = Some(text);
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
        Self::visit_text_scalars(input, |[a, b], value| {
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
            Ok(())
        })
    }

    // A scalar C field expands by at most five bytes, a Z by two.
    // Stage a short ordered suffix before exposing it to the caller.
    // Unsupported types and ambiguous keys still use the checked table.
    fn append_ordered_text(input: &[u8], out: &mut String) -> Option<()> {
        let mut scratch = [0; 337];
        let n = Self::ordered_ascii_suffix(input, &mut scratch)?;
        out.push_str(std::str::from_utf8(&scratch[..n]).ok()?);
        Some(())
    }

    // The extra byte lets a final record writer add a newline.
    pub(super) fn ordered_ascii_suffix(input: &[u8], scratch: &mut [u8; 337]) -> Option<usize> {
        const LIMIT: usize = 256;
        if input.len() > LIMIT {
            return None;
        }
        let mut pos = 0;
        let mut fields = input;
        let mut previous = i16::MIN;
        for _ in 0..16 {
            if fields.is_empty() {
                break;
            }
            let (&[a, b, kind], payload) = fields.split_first_chunk::<3>()?;
            let key = i16::from_le_bytes([a, b]);
            if key <= previous
                || !a.is_ascii_alphabetic()
                || !b.is_ascii_alphanumeric()
                || [a, b] == *b"CG"
            {
                return None;
            }
            previous = key;
            match kind {
                b'C' => {
                    let (&n, tail) = payload.split_first()?;
                    fields = tail;
                    // Each complete C field uses at least four input
                    // bytes. Its nine output slots always fit, even for
                    // the last allowed field. Ignore the spare digits.
                    const DECIMAL: [[u8; 4]; 256] = {
                        let mut table = [[0; 4]; 256];
                        let mut i = 0;
                        while i < 256 {
                            let n = i as u8;
                            let units = b'0' + n % 10;
                            let tens = b'0' + (n / 10) % 10;
                            table[i] = if n < 10 {
                                [1, units, 0, 0]
                            } else if n < 100 {
                                [2, tens, units, 0]
                            } else {
                                [3, b'0' + n / 100, tens, units]
                            };
                            i += 1;
                        }
                        table
                    };
                    let [width, x, y, z] = DECIMAL[usize::from(n)];
                    scratch[pos..pos + 9].copy_from_slice(&[9, a, b, b':', b'i', b':', x, y, z]);
                    pos += 6 + usize::from(width);
                }
                b'Z' => {
                    let len = memchr::memchr(0, payload)?;
                    fields = &payload[len + 1..];
                    scratch[pos..pos + 6].copy_from_slice(&[9, a, b, b':', b'Z', b':']);
                    pos += 6;
                    scratch[pos..pos + len].copy_from_slice(&payload[..len]);
                    pos += len;
                }
                _ => return None,
            }
        }
        let suffix = &scratch[..pos];
        if !fields.is_empty() || !suffix.is_ascii() {
            return None;
        }
        Some(pos)
    }

    pub(super) fn append_text_scalars(input: &[u8], out: &mut String) -> bool {
        use std::fmt::Write;
        if Self::append_ordered_text(input, out).is_some() {
            return true;
        }
        Self::visit_text_scalars(input, |[a, b], value| {
            out.push('\t');
            out.push(char::from(a));
            out.push(char::from(b));
            match value {
                Scalar::Text(text) => {
                    out.push_str(":Z:");
                    out.push_str(std::str::from_utf8(text).expect("validated ASCII tag"));
                }
                Scalar::Number(n) => {
                    out.push_str(":i:");
                    if let Ok(value) = i32::try_from(n) {
                        super::SAMRecord::append_sam_number(out, value);
                    } else {
                        // Positive BAM I values may exceed the signed 32-bit range.
                        write!(out, "{n}").expect("writing to a String is infallible");
                    }
                }
            }
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap_or_else(|err| match err {})
    }

    fn visit_text_scalars<'a, E>(
        input: &'a [u8],
        mut emit: impl FnMut([u8; 2], Scalar<'a>) -> Result<(), E>,
    ) -> Result<bool, E> {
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
            emit(key.to_le_bytes(), value)?;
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
    // The two PG staging paths decline an unterminated value. Keep the
    // original error-producing decoder for ordinary attribute getters.
    fn program_text(&mut self) -> Option<&'a [u8]> {
        let n = memchr::memchr(0, self.0)?;
        let (text, rest) = self.0.split_at(n);
        self.0 = &rest[1..];
        Some(text)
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
