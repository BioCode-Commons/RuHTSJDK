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
    util::{BinaryCodec, StringUtil},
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

    // Validate short, scalar-only blocks without allocating strings and
    // list nodes for unrelated fields. Decline CG, duplicate tails, arrays,
    // hex, unknown types and any malformed length. The original checked
    // decoder owns all diagnostics and nontrivial list semantics.
    pub(super) fn validationTags(block: &[u8]) -> Option<Option<Node>> {
        if !(16..=256).contains(&block.len()) {
            return None;
        }
        let mut bytes = Bytes(block);
        let mut head: Option<Node> = None;
        let mut tail = None;
        while !bytes.0.is_empty() {
            let tag = i16::from_le_bytes(bytes.fixed().ok()?);
            if tail == Some(tag) || tag == i16::from_le_bytes(*b"CG") {
                return None;
            }
            tail = tail.max(Some(tag));
            let kind = bytes.byte().ok()?;
            let size = match kind {
                b'A' | b'c' | b'C' => 1,
                b's' | b'S' => 2,
                b'i' | b'I' | b'f' => 4,
                b'Z' => bytes.0.iter().position(|&b| b == 0)? + 1,
                _ => return None,
            };
            if Self::projected(tag) {
                let entry = Node::decoded(tag, bytes.scalar(kind).ok()?, false);
                if let Some(first) = &mut head {
                    first.insert(entry).ok()?;
                } else {
                    head = Some(entry);
                }
            } else {
                bytes.take(size).ok()?;
            }
        }
        Some(head)
    }

    pub(super) fn projected(tag: i16) -> bool {
        matches!(
            &tag.to_le_bytes(),
            b"RG" | b"MQ" | b"SA" | b"PG" | b"RX" | b"BQ"
        )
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
        let mut nodes: Vec<Node> = Vec::new();
        let mut tail = None;
        let mut detached = false;
        while !bytes.0.is_empty() {
            let tag = i16::from_le_bytes(bytes.fixed()?);
            let kind = bytes.byte()?;
            let entry = if kind == b'B' {
                bytes.array()?
            } else {
                TagValueAndUnsignedArrayFlag::signed(bytes.scalar(kind)?)
            };
            let node = Node::decoded(tag, entry.value, entry.isUnsignedArray);
            if tail.is_none_or(|last| tag > last) {
                if !detached {
                    nodes.push(node);
                }
                tail = Some(tag);
            } else {
                // Java replaces an equal tail through head.insert but keeps
                // the old tail reference. Later appends to it are unreachable.
                if tail == Some(tag) {
                    detached = true;
                }
                match nodes.binary_search_by_key(&tag, Node::tag) {
                    Ok(i) => nodes[i] = node,
                    Err(i) => nodes.insert(i, node),
                }
            }
        }
        Ok(nodes
            .into_iter()
            .rev()
            .fold(None, |next, n| Some(n.prepend(next))))
    }
}

struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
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
        let n = self.0.iter().position(|&x| x == 0).ok_or_else(|| {
            Error::Format("Null-terminated string tag value is not null terminated.".to_owned())
        })?;
        Ok(StringUtil::bytesToString(&self.take(n + 1)?[..n]))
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
    fn array(&mut self) -> Result<TagValueAndUnsignedArrayFlag, Error> {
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
