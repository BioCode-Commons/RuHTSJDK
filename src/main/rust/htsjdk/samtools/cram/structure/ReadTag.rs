/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! CRAM tag identifiers, typed SAM values and little-endian value payloads.
//! Decoding a B array discards its unsigned flag, just as HTSJDK ReadTag does.
//! Call writeSingleValue with an explicit unsigned flag to select C, S or I.
#![allow(non_snake_case)]

use super::TagKeyInfo;
use crate::htsjdk::samtools::{
    util::{decode_utf8, StringUtil, TupleElement},
    BinaryTagCodec, SAMTag, SAMTagAndValue, SAMTagArray, SAMTagValue as Value,
    ValidationStringency,
};
use std::{
    borrow::Cow,
    fmt,
    hash::{DefaultHasher, Hash, Hasher},
    sync::OnceLock,
};

/// The class and nullable message of a rejected tag operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadTagError {
    class: &'static str,
    message: Option<String>,
}
impl ReadTagError {
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }

    fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
        }
    }
    fn underflow() -> Self {
        Self {
            class: "java.nio.BufferUnderflowException",
            message: None,
        }
    }
    fn overflow() -> Self {
        Self {
            class: "java.nio.BufferOverflowException",
            message: None,
        }
    }
    fn cast(value: &Value, target: &str) -> Self {
        let name = value.className();
        Self::new("java.lang.ClassCastException", format!("class {name} cannot be cast to class {target} ({name} and {target} are in module java.base of loader 'bootstrap')"))
    }
    fn bad_type(kind: u8, array: bool) -> Self {
        let code =
            char::from_u32(u32::from(kind as i8 as u16)).unwrap_or(char::REPLACEMENT_CHARACTER);
        let description = if array { "tag array" } else { "tag" };
        Self::new(
            "htsjdk.samtools.SAMFormatException",
            format!("Unrecognized {description} type: {code}"),
        )
    }
}
impl fmt::Display for ReadTagError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.class))
    }
}
impl std::error::Error for ReadTagError {}
use ReadTagError as Error;

#[derive(Clone, Debug)]
pub struct ReadTag {
    key: Cow<'static, str>,
    // Only derived tags have a colon-separated spelling. The writer uses
    // the packed identifier and never asks for that extra string.
    key_and_type: Option<OnceLock<String>>,
    pub keyType3BytesAsInt: i32,
    kind: char,
    value: Value,
    code: i16,
    index: i8,
}

impl ReadTag {
    pub fn new(id: i32, mut data: &[u8], stringency: ValidationStringency) -> Result<Self, Error> {
        let [_, a, b, t] = id.to_be_bytes();
        let key = String::from_iter([char::from(a), char::from(b)]);
        let kind = char::from(t);
        let value = Self::readSingleValue(t, &mut data, stringency)?;
        Ok(Self {
            code: binary_tag(&key)?,
            keyType3BytesAsInt: id,
            key: Cow::Owned(key),
            kind,
            value,
            key_and_type: None,
            index: 0,
        })
    }

    /// Copy the cached metadata so that the decoded tag can outlive the dictionary.
    pub fn fromCached(
        cached: &TagKeyInfo,
        mut data: &[u8],
        stringency: ValidationStringency,
    ) -> Result<Self, Error> {
        let value = Self::readSingleValue(cached.r#type as u8, &mut data, stringency)?;
        Ok(Self {
            // TagKeyInfo is public, so do not assume a caller supplied
            // matching text and code when borrowing the interned name.
            key: match SAMTag::makeStringTag(cached.code) {
                Ok(name) if name == cached.key => Cow::Borrowed(name),
                _ => Cow::Owned(cached.key.clone()),
            },
            key_and_type: None,
            keyType3BytesAsInt: cached.keyType3BytesAsInt,
            kind: cached.r#type,
            value,
            code: cached.code,
            index: 0,
        })
    }

    pub fn name3BytesToInt(name: &[u8]) -> Result<i32, Error> {
        let [a, b, c, ..] = name else {
            let n = name.len();
            return Err(Error::new(
                "java.lang.ArrayIndexOutOfBoundsException",
                format!("Index {n} out of bounds for length {n}"),
            ));
        };
        Ok(i32::from_be_bytes([0, *a, *b, *c]))
    }
    pub fn nameType3BytesToInt(name: &str, kind: char) -> Result<i32, Error> {
        let mut chars = name.encode_utf16();
        let (Some(a), Some(b)) = (chars.next(), chars.next()) else {
            let n = name.encode_utf16().count();
            return Err(Error::new(
                "java.lang.StringIndexOutOfBoundsException",
                if name.chars().all(|c| (c as u32) <= 0xff) {
                    format!("String index out of range: {n}")
                } else {
                    format!("index {n}, length {n}")
                },
            ));
        };
        Ok(i32::from_be_bytes([0, a as u8, b as u8, kind as u8]))
    }
    pub fn intToNameType(value: i32, with_colon: bool) -> String {
        let [_, a, b, c] = value.to_be_bytes();
        decode_utf8(if with_colon {
            vec![a, b, b':', c]
        } else {
            vec![a, b, c]
        })
    }
    pub fn intToNameType3Bytes(value: i32) -> String {
        Self::intToNameType(value, false)
    }
    pub fn intToNameType4Bytes(value: i32) -> String {
        Self::intToNameType(value, true)
    }

    pub fn createSAMTag(&self) -> SAMTagAndValue {
        SAMTagAndValue::new(self.key.clone(), self.value.clone())
    }
    pub fn deriveTypeFromKeyAndType(
        key_and_type: &str,
        value: impl Into<Value>,
    ) -> Result<Self, Error> {
        let mut units = key_and_type.encode_utf16();
        let (Some(a), Some(b), Some(_), Some(t), None) = (
            units.next(),
            units.next(),
            units.next(),
            units.next(),
            units.next(),
        ) else {
            return Err(Error::new(
                "java.lang.RuntimeException",
                format!("Tag key and type must be 4 char long: {key_and_type}"),
            ));
        };
        // Java uses charAt(3) without checking that charAt(2) is a colon.
        let key = String::from_utf16_lossy(&[a, b]);
        let kind = char::from_u32(u32::from(t)).unwrap_or(char::REPLACEMENT_CHARACTER);
        Self::derived(Cow::Owned(key), kind, value.into())
    }
    pub fn deriveTypeFromValue(key: &str, value: impl Into<Value>) -> Result<Self, Error> {
        if key.encode_utf16().count() != 2 {
            return Err(Error::new(
                "java.lang.RuntimeException",
                format!("Tag key must be 2 char long: {key}"),
            ));
        }
        Self::from_value(Cow::Owned(key.to_owned()), value.into())
    }
    // Equivalence: EQH-CRAM-TAGS
    pub(crate) fn from_attribute(key: &'static str, value: Value) -> Result<Self, Error> {
        // SAMTag::makeStringTag always returns exactly two code units.
        Self::from_value(Cow::Borrowed(key), value)
    }
    // Equivalence: EQH-CRAM-TAGS
    fn from_value(key: Cow<'static, str>, value: Value) -> Result<Self, Error> {
        if let Value::Long(n) = &value {
            if *n > i64::from(u32::MAX) {
                return Err(Error::new(
                    "java.lang.IllegalArgumentException",
                    format!("Integer attribute value too large: {n}"),
                ));
            }
        }
        let kind = BinaryTagCodec::getTagValueType(&value).map_err(|e| Error {
            class: e.className(),
            message: e.getMessage(),
        })?;
        Self::derived(key, kind, value)
    }
    // Equivalence: EQH-CRAM-TAGS
    fn derived(key: Cow<'static, str>, kind: char, value: Value) -> Result<Self, Error> {
        Ok(Self {
            code: binary_tag(&key)?,
            keyType3BytesAsInt: Self::nameType3BytesToInt(&key, kind)?,
            key_and_type: Some(OnceLock::new()),
            key,
            kind,
            value,
            index: 0,
        })
    }

    pub fn getKey(&self) -> &str {
        &self.key
    }
    // Equivalence: EQH-CRAM-TAGS
    /// The key and the type without a separator.
    pub fn keyType3Bytes(&self) -> String {
        format!("{}{}", self.key, self.kind)
    }
    pub(crate) fn into_key_and_value(self) -> (Cow<'static, str>, Value) {
        (self.key, self.value)
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        self.key
            .encode_utf16()
            .zip(other.key.encode_utf16())
            .find_map(|(a, b)| (a != b).then(|| i32::from(a) - i32::from(b)))
            .unwrap_or(0)
    }
    pub fn getValue(&self) -> &Value {
        &self.value
    }
    pub fn getType(&self) -> char {
        self.kind
    }
    pub fn getKeyAndType(&self) -> Option<&str> {
        self.key_and_type.as_ref().map(|s| {
            s.get_or_init(|| format!("{}:{}", self.key, self.kind))
                .as_str()
        })
    }
    pub fn getValueAsByteArray(&self) -> Result<Vec<u8>, Error> {
        Self::writeSingleValue(self.kind as u8, &self.value, false)
    }
    // Equivalence: EQH-CRAM-POOL
    /// Whether `getValueAsByteArray` succeeds. It can be false for a very long value that is fine.
    pub(crate) fn encodable(&self) -> bool {
        const LIMIT: usize = 1 << 20;
        match (&self.value, self.kind) {
            (Value::String(s), 'Z') => s.len() < LIMIT,
            (Value::Character(_), 'A') | (Value::Integer(_), 'C') => true,
            (Value::Long(_), 'I') | (Value::Float(_), 'f') => true,
            (value, 'c' | 's' | 'S' | 'i') => value.asInteger().is_some(),
            (Value::ByteArray(a), 'B') => a.len() < LIMIT,
            (Value::ShortArray(a), 'B') => a.len() < LIMIT,
            (Value::IntArray(a), 'B') => a.len() < LIMIT,
            (Value::FloatArray(a), 'B') => a.len() < LIMIT,
            _ => false,
        }
    }
    pub fn setIndex(&mut self, index: i8) {
        self.index = index;
    }
    pub fn getIndex(&self) -> i8 {
        self.index
    }
    /// Encode one bare value. HTSJDK uses a fixed 10 MiB byte buffer and
    /// downcasts C to Integer and I to Long even if another Number would fit.
    pub fn writeSingleValue(kind: u8, value: &Value, unsigned: bool) -> Result<Vec<u8>, Error> {
        let number = || match value {
            Value::Float(n) => Ok(*n as i32),
            _ => value
                .asInteger()
                .map(|n| n as i32)
                .ok_or_else(|| Error::cast(value, "java.lang.Number")),
        };
        Ok(match kind {
            b'Z' => {
                let Value::String(s) = value else {
                    return Err(Error::cast(value, "java.lang.String"));
                };
                let n = if s.is_ascii() {
                    s.len()
                } else {
                    s.chars().count()
                };
                if n >= MAX_BYTES {
                    return Err(Error::overflow());
                }
                let mut bytes = Vec::with_capacity(n + 1);
                if s.is_ascii() {
                    bytes.extend_from_slice(s.as_bytes());
                } else {
                    bytes.extend(s.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }));
                }
                bytes.push(0);
                bytes
            }
            b'A' => {
                let Value::Character(c) = value else {
                    return Err(Error::cast(value, "java.lang.Character"));
                };
                vec![*c as u8]
            }
            b'I' => {
                let Value::Long(n) = value else {
                    return Err(Error::cast(value, "java.lang.Long"));
                };
                (*n as u32).to_le_bytes().to_vec()
            }
            b'i' => number()?.to_le_bytes().to_vec(),
            b's' | b'S' => (number()? as i16).to_le_bytes().to_vec(),
            b'c' => vec![number()? as u8],
            b'C' => {
                let Value::Integer(n) = value else {
                    return Err(Error::cast(value, "java.lang.Integer"));
                };
                vec![*n as u8]
            }
            b'f' => {
                let Value::Float(n) = value else {
                    return Err(Error::cast(value, "java.lang.Float"));
                };
                n.to_le_bytes().to_vec()
            }
            b'H' => {
                let Value::ByteArray(bytes) = value else {
                    return Err(Error::cast(value, "[B"));
                };
                if bytes.len() > (MAX_BYTES - 1) / 2 {
                    return Err(Error::overflow());
                }
                let mut v = bytes.read(StringUtil::bytesToHexString).into_bytes();
                v.push(0);
                v
            }
            b'B' => match value {
                Value::ByteArray(a) => a.read(|v| {
                    let mut out = array_header(if unsigned { b'C' } else { b'c' }, v.len(), 1)?;
                    out.extend_from_slice(v);
                    Ok::<_, Error>(out)
                })?,
                Value::ShortArray(a) => {
                    write_array(if unsigned { b'S' } else { b's' }, a, i16::to_le_bytes)?
                }
                Value::IntArray(a) => {
                    write_array(if unsigned { b'I' } else { b'i' }, a, i32::to_le_bytes)?
                }
                Value::FloatArray(a) => write_array(b'f', a, f32::to_le_bytes)?,
                _ => {
                    return Err(Error::new(
                        "htsjdk.samtools.SAMException",
                        format!("Unrecognized array value type: class {}", value.className()),
                    ))
                }
            },
            _ => return Err(Error::bad_type(kind, false)),
        })
    }

    /// Advance the input slice just as a little-endian ByteBuffer advances.
    /// Masking a four-byte I already guarantees a valid unsigned integer, so
    /// none of the three validation policies produces an additional error.
    pub fn readSingleValue(
        kind: u8,
        input: &mut &[u8],
        _stringency: ValidationStringency,
    ) -> Result<Value, Error> {
        Ok(match kind {
            b'Z' => Value::String(read_string(input)?),
            b'A' => Value::Character(take::<1>(input)?[0] as i8 as u16),
            b'I' => {
                let n = u32::from_le_bytes(take(input)?);
                if n > i32::MAX as u32 {
                    Value::Long(i64::from(n))
                } else {
                    Value::Integer(n as i32)
                }
            }
            b'i' => Value::Integer(i32::from_le_bytes(take(input)?)),
            b's' => Value::Integer(i32::from(i16::from_le_bytes(take(input)?))),
            b'S' => Value::Integer(i32::from(u16::from_le_bytes(take(input)?))),
            b'c' => Value::Integer(i32::from(take::<1>(input)?[0] as i8)),
            b'C' => Value::Integer(i32::from(take::<1>(input)?[0])),
            b'f' => Value::Float(f32::from_le_bytes(take(input)?)),
            b'H' => StringUtil::hexStringToBytes(&read_string(input)?)
                .map_err(|s| Error::new("java.lang.NumberFormatException", s))?
                .into(),
            b'B' => read_array(input)?,
            _ => return Err(Error::bad_type(kind, false)),
        })
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        let hash = match &self.value {
            Value::ByteArray(a) => array_identity(a),
            Value::ShortArray(a) => array_identity(a),
            Value::IntArray(a) => array_identity(a),
            Value::FloatArray(a) => array_identity(a),
            v => v.hashCode(),
        };
        [
            self.key.javaHashCode(),
            self.getKeyAndType().javaHashCode(),
            self.keyType3Bytes().javaHashCode(),
            self.keyType3BytesAsInt,
            self.kind as i32,
            hash,
            i32::from(self.code),
            i32::from(self.index),
        ]
        .into_iter()
        .fold(1_i32, |h, x| h.wrapping_mul(31).wrapping_add(x))
    }
}

impl PartialEq for ReadTag {
    fn eq(&self, other: &Self) -> bool {
        self.keyType3BytesAsInt == other.keyType3BytesAsInt
            && self.kind == other.kind
            && self.code == other.code
            && self.index == other.index
            && self.key == other.key
            && self.key_and_type.is_some() == other.key_and_type.is_some()
            && match (&self.value, &other.value) {
                (Value::ByteArray(a), Value::ByteArray(b)) => a.sharesStorage(b),
                (Value::ShortArray(a), Value::ShortArray(b)) => a.sharesStorage(b),
                (Value::IntArray(a), Value::IntArray(b)) => a.sharesStorage(b),
                (Value::FloatArray(a), Value::FloatArray(b)) => a.sharesStorage(b),
                (a, b) => a == b,
            }
    }
}
impl Eq for ReadTag {}

// Objects.hash treats a primitive array as one object with identity semantics.
// As on the JVM, the numeric identity hash is local to the running process.
fn array_identity<T: Copy>(a: &SAMTagArray<T>) -> i32 {
    a.read(|v| {
        let mut hasher = DefaultHasher::new();
        v.as_ptr().hash(&mut hasher);
        hasher.finish() as i32
    })
}

fn binary_tag(key: &str) -> Result<i16, Error> {
    SAMTag::makeBinaryTag(key).map_err(|s| Error::new("java.lang.IllegalArgumentException", s))
}

const MAX_BYTES: usize = 10 * 1024 * 1024;
fn array_header(kind: u8, count: usize, width: usize) -> Result<Vec<u8>, Error> {
    if count > (MAX_BYTES - 5) / width {
        return Err(Error::overflow());
    }
    let mut out = Vec::with_capacity(5 + count * width);
    out.push(kind);
    out.extend_from_slice(&(count as i32).to_le_bytes());
    Ok(out)
}
fn write_array<T: Copy, const N: usize>(
    kind: u8,
    array: &SAMTagArray<T>,
    encode: impl Fn(T) -> [u8; N],
) -> Result<Vec<u8>, Error> {
    array.read(|values| {
        let mut out = array_header(kind, values.len(), N)?;
        for &v in values {
            out.extend_from_slice(&encode(v));
        }
        Ok(out)
    })
}
fn take<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], Error> {
    let (v, rest) = input
        .split_first_chunk::<N>()
        .ok_or_else(Error::underflow)?;
    *input = rest;
    Ok(*v)
}
fn read_string(input: &mut &[u8]) -> Result<String, Error> {
    let Some(n) = input.iter().position(|&b| b == 0) else {
        *input = &[];
        return Err(Error::underflow());
    };
    let value = StringUtil::bytesToString(&input[..n]);
    *input = &input[n + 1..];
    Ok(value)
}
fn read_array(input: &mut &[u8]) -> Result<Value, Error> {
    let kind = take::<1>(input)?[0];
    let count = i32::from_le_bytes(take(input)?);
    let width = match kind.to_ascii_lowercase() {
        b'c' => 1,
        b's' => 2,
        b'i' | b'f' => 4,
        _ => return Err(Error::bad_type(kind, true)),
    };
    let count = usize::try_from(count)
        .map_err(|_| Error::new("java.lang.NegativeArraySizeException", count.to_string()))?;
    // The byte array is a bulk get. Wider elements are read one at a time.
    // Check against the whole remainder before allocating for an untrusted count.
    if count > input.len() / width {
        if width > 1 {
            *input = &input[input.len() / width * width..];
        }
        return Err(Error::underflow());
    }
    let (bytes, rest) = input.split_at(count * width);
    *input = rest;
    Ok(match kind.to_ascii_lowercase() {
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
        _ => unreachable!("unknown array type rejected above"),
    })
}
