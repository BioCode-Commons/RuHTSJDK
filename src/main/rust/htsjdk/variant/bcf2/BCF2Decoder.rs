/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Decode typed BCF values from a single record block. Strings use the
//! reference runtime's UTF-8 charset. A missing scalar or an entirely
//! missing vector returns VariantAttribute::Null.
#![allow(non_snake_case)]
use super::{BCF2Error as Error, BCF2Type as Type, BCF2Utils as Utils};
use crate::htsjdk::{
    samtools::{cram::io::CramInput, util::decode_utf8},
    variant::variantcontext::VariantAttribute as Value,
};
use std::io::{self, Cursor, Read};

// Keep Java's distinction between EOF and a transient zero-length read.
// A native reader reports EOF as zero on a non-empty request.
struct NativeInput<'a, R: ?Sized>(&'a mut R);
impl<R: Read + ?Sized> CramInput for NativeInput<'_, R> {
    fn read_bytes(&mut self, bytes: &mut [u8]) -> io::Result<i32> {
        match self.0.read(bytes)? {
            0 if !bytes.is_empty() => Ok(-1),
            n => Ok(n as i32),
        }
    }
}
fn block_error(_: io::Error) -> Error {
    Error::tribble("I/O error while reading BCF2 file")
}

#[derive(Debug, Default)]
pub struct BCF2Decoder {
    record: Option<Cursor<Vec<u8>>>,
}
impl BCF2Decoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn fromRecordBytes(bytes: impl Into<Vec<u8>>) -> Self {
        let mut result = Self::new();
        result.setRecordBytes(bytes);
        result
    }
    fn validate_read(actual: i64, attempts: i32, expected: i32) -> Result<(), Error> {
        if actual < i64::from(expected) {
            return Err(Error::tribble(format!("Failed to read next complete record: expected {expected} bytes but read only {actual} after {attempts} iterations")));
        }
        Ok(())
    }
    pub fn readNextBlock(
        &mut self,
        blockSizeInBytes: i32,
        stream: &mut (impl Read + ?Sized),
    ) -> Result<(), Error> {
        self.readNextBlockFromInput(blockSizeInBytes, &mut NativeInput(stream))
    }
    /// Java-style range callbacks can observe the original destination and
    /// cumulative offset when a source returns short reads.
    pub fn readNextBlockFromInput(
        &mut self,
        blockSizeInBytes: i32,
        stream: &mut (impl CramInput + ?Sized),
    ) -> Result<(), Error> {
        self.read_record(blockSizeInBytes, stream, usize::MAX)
    }
    /// BCF2Codec obtains sizes from an untrusted file. Grow those internal
    /// reads only as bytes arrive instead of allocating the entire declared
    /// size before the first byte. The public range API uses one destination.
    pub(super) fn read_file_block(
        &mut self,
        size: i32,
        stream: &mut (impl Read + ?Sized),
    ) -> Result<(), Error> {
        self.read_record(size, &mut NativeInput(stream), 1024 * 1024)
    }
    fn read_record(
        &mut self,
        blockSizeInBytes: i32,
        stream: &mut (impl CramInput + ?Sized),
        initial: usize,
    ) -> Result<(), Error> {
        let expected = usize::try_from(blockSizeInBytes)
            .map_err(|_| Error::tribble(format!("Invalid block size {blockSizeInBytes}")))?;
        let mut bytes = Vec::new();
        let mut offset = 0;
        while offset < expected {
            if offset == bytes.len() {
                let size = expected.min(if offset == 0 { initial } else { offset * 2 });
                bytes
                    .try_reserve_exact(size - offset)
                    .map_err(|_| Error::new("java.lang.OutOfMemoryError", "Java heap space"))?;
                bytes.resize(size, 0);
            }
            let remaining = (bytes.len() - offset) as i32;
            let n = stream
                .read_range(&mut bytes, offset as i32, remaining)
                .map_err(block_error)?;
            if n == -1 {
                break;
            }
            if n < 0 || n > remaining {
                return Err(block_error(io::ErrorKind::InvalidData.into()));
            }
            offset += n as usize;
        }
        // The upstream iteration counter is initialized but never advanced.
        Self::validate_read(offset as i64, 0, blockSizeInBytes)?;
        self.setRecordBytes(bytes);
        Ok(())
    }
    pub fn skipNextBlock(
        &mut self,
        blockSizeInBytes: i32,
        stream: &mut (impl Read + ?Sized),
    ) -> Result<(), Error> {
        self.skipNextBlockFromInput(blockSizeInBytes, &mut NativeInput(stream))
    }
    /// A Java InputStream may implement skip without reading. A short
    /// skip is a failed block, not a request to try skipping again.
    pub fn skipNextBlockFromInput(
        &mut self,
        blockSizeInBytes: i32,
        stream: &mut (impl CramInput + ?Sized),
    ) -> Result<(), Error> {
        let skipped = stream
            .skip_bytes(i64::from(blockSizeInBytes))
            .map_err(block_error)?;
        Self::validate_read(skipped, 1, blockSizeInBytes)?;
        self.record = None;
        Ok(())
    }
    pub fn getRecordBytes(&self) -> Option<&[u8]> {
        self.record.as_ref().map(|r| r.get_ref().as_slice())
    }
    /// Transfer the completed block to the lazy genotype record. This
    /// decoder reads a fresh block before looking at the next site.
    pub(super) fn takeRecordBytes(&mut self) -> Vec<u8> {
        self.record
            .take()
            .map(Cursor::into_inner)
            .unwrap_or_default()
    }
    pub fn getBlockSize(&self) -> Result<i32, Error> {
        self.getRecordBytes()
            .map(|v| v.len() as i32)
            .ok_or_else(|| {
                Error::null("Cannot read the array length because \"this.recordBytes\" is null")
            })
    }
    pub fn blockIsFullyDecoded(&self) -> Result<bool, Error> {
        let r=self.record.as_ref().ok_or_else(||Error::null("Cannot invoke \"java.io.ByteArrayInputStream.available()\" because \"this.recordStream\" is null"))?;
        Ok(r.position() >= r.get_ref().len() as u64)
    }
    pub fn setRecordBytes(&mut self, recordBytes: impl Into<Vec<u8>>) {
        self.record = Some(Cursor::new(recordBytes.into()));
    }
    fn input(&mut self) -> Result<&mut Cursor<Vec<u8>>, Error> {
        self.record.as_mut().ok_or_else(|| {
            Error::null("Cannot invoke \"java.io.InputStream.read()\" because \"stream\" is null")
        })
    }
    // A one-byte CHAR containing a canonical base cannot be a missing
    // value, a string list or a partial UTF-8 code unit. Do not advance
    // on other payloads, including a descriptor truncated before its base.
    pub(super) fn take_literal_base(&mut self) -> Option<u8> {
        let record = self.record.as_mut()?;
        let start = usize::try_from(record.position()).ok()?;
        let &[0x17, base, ..] = record.get_ref().get(start..)? else {
            return None;
        };
        if !matches!(base.to_ascii_uppercase(), b'A' | b'C' | b'G' | b'T' | b'N') {
            return None;
        }
        record.set_position((start + 2) as u64);
        Some(base)
    }
    // Only consume valid keys with complete inline numeric payloads.
    // For all other pairs the ordinary decoder keeps the original bad-key
    // precedence, missing values, and partial-read cursor positions.
    pub(super) fn take_inline_info(&mut self, dictionary_len: usize) -> Option<(i32, Value)> {
        let record = self.record.as_mut()?;
        let pos = usize::try_from(record.position()).ok()?;
        let data = record.get_ref().get(pos..)?;
        let (key, rest) = match data {
            [0x11, a, rest @ ..] => (i32::from(*a as i8), rest),
            [0x12, a, b, rest @ ..] => (i32::from(i16::from_le_bytes([*a, *b])), rest),
            [0x13, a, b, c, d, rest @ ..] => (i32::from_le_bytes([*a, *b, *c, *d]), rest),
            _ => return None,
        };
        if key as usize >= dictionary_len {
            return None;
        }
        let (value, ty) = match rest {
            [0x11, a, ..] => (i32::from(*a as i8), Type::INT8),
            [0x12, a, b, ..] => (i32::from(i16::from_le_bytes([*a, *b])), Type::INT16),
            [0x13, a, b, c, d, ..] => (i32::from_le_bytes([*a, *b, *c, *d]), Type::INT32),
            [0x15, a, b, c, d, ..] => (i32::from_le_bytes([*a, *b, *c, *d]), Type::FLOAT),
            _ => return None,
        };
        let value = if value == ty.getMissingBytes() {
            Value::Null
        } else if ty == Type::FLOAT {
            Value::Double(f64::from(f32::from_bits(value as u32)))
        } else {
            Value::Integer(value)
        };
        let consumed = data.len() - rest.len() + 1 + ty.getSizeInBytes() as usize;
        record.set_position((pos + consumed) as u64);
        Some((key, value))
    }
    pub fn decodeTypedValue(&mut self) -> Result<Value, Error> {
        let descriptor = self.readTypeDescriptor()?;
        self.decodeTypedValueWithDescriptor(descriptor)
    }
    pub fn decodeTypedValueWithDescriptor(&mut self, descriptor: u8) -> Result<Value, Error> {
        // A single inline number needs neither extended-size decoding nor
        // collection dispatch. Strings and unusual descriptors stay general.
        match descriptor {
            0x11 => self.decodeSingleValue(Type::INT8),
            0x12 => self.decodeSingleValue(Type::INT16),
            0x13 => self.decodeSingleValue(Type::INT32),
            0x15 => self.decodeSingleValue(Type::FLOAT),
            _ => {
                let size = self.decodeNumberOfElements(descriptor)?;
                self.decodeTypedValueWithSize(descriptor, size)
            }
        }
    }
    fn value_type(descriptor: u8) -> Result<Type, Error> {
        Utils::decodeType(descriptor)?.ok_or_else(||Error::null("Cannot invoke \"htsjdk.variant.bcf2.BCF2Type.read(java.io.InputStream)\" because \"type\" is null"))
    }
    pub fn decodeTypedValueWithSize(&mut self, descriptor: u8, size: i32) -> Result<Value, Error> {
        if size == 0 {
            return Ok(Value::Null);
        }
        let ty = Self::value_type(descriptor)?;
        if ty == Type::CHAR {
            return self.decode_literal_string(size);
        }
        if size == 1 {
            return self.decodeSingleValue(ty);
        }
        if size < 0 {
            return Err(Error::argument(format!("Illegal Capacity: {size}")));
        }
        let mut values = Vec::new();
        for _ in 0..size {
            let x = self.decodeSingleValue(ty)?;
            if !matches!(x, Value::Null) {
                values.push(x);
            }
        }
        Ok(if values.is_empty() {
            Value::Null
        } else {
            Value::List(values)
        })
    }
    pub fn decodeSingleValue(&mut self, ty: Type) -> Result<Value, Error> {
        let value = self.decodeInt(ty)?;
        if value == ty.getMissingBytes() {
            return Ok(Value::Null);
        }
        match ty {
            Type::INT8 | Type::INT16 | Type::INT32 => Ok(Value::Integer(value)),
            Type::FLOAT => Ok(Value::Double(f64::from(f32::from_bits(value as u32)))),
            Type::CHAR => Ok(Value::Integer(value & 255)),
            Type::MISSING => Err(Error::tribble(format!(
                "BCF2 codec doesn't know how to decode type {ty}"
            ))),
        }
    }
    fn decode_literal_string(&mut self, size: i32) -> Result<Value, Error> {
        if size < 0 {
            return Err(Error::new(
                "java.lang.NegativeArraySizeException",
                size.to_string(),
            ));
        }
        let record = self.input()?;
        let begin = record.position() as usize;
        let end = record
            .get_ref()
            .len()
            .min(begin.saturating_add(size as usize));
        let bytes = &record.get_ref()[begin..end];
        let len = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let text = decode_utf8(bytes[..len].to_vec());
        record.set_position(end as u64);
        if text.is_empty() {
            return Ok(Value::Null);
        }
        if Utils::isCollapsedString(&text) {
            Ok(Value::List(
                Utils::explodeStringList(&text)?
                    .into_iter()
                    .map(Value::String)
                    .collect(),
            ))
        } else {
            Ok(Value::String(text))
        }
    }
    pub fn decodeNumberOfElements(&mut self, descriptor: u8) -> Result<i32, Error> {
        if Utils::sizeIsOverflow(descriptor) {
            let length_type = self.readTypeDescriptor()?;
            self.decodeIntWithDescriptor(length_type, -1)
        } else {
            Ok(Utils::decodeSize(descriptor))
        }
    }
    pub fn decodeIntWithDescriptor(
        &mut self,
        descriptor: u8,
        missingValue: i32,
    ) -> Result<i32, Error> {
        let ty = Self::value_type(descriptor)?;
        let value = self.decodeInt(ty)?;
        Ok(if value == ty.getMissingBytes() {
            missingValue
        } else {
            value
        })
    }
    pub fn decodeInt(&mut self, ty: Type) -> Result<i32, Error> {
        if ty.isMissingType() {
            return Err(Error::argument("Cannot read MISSING type"));
        }
        let record = self.input()?;
        let position = record.position();
        // These bytes already reside in memory. A complete primitive can be
        // read in one step. A short record must keep the existing EOF and
        // cursor behavior for subsequent reads.
        let bytes = &record.get_ref()[position as usize..];
        let value = match (ty, bytes) {
            (Type::INT8 | Type::CHAR, [a, ..]) => i32::from(*a as i8),
            (Type::INT16, [a, b, ..]) => i32::from(i16::from_le_bytes([*a, *b])),
            (Type::INT32 | Type::FLOAT, [a, b, c, d, ..]) => i32::from_le_bytes([*a, *b, *c, *d]),
            _ => return ty.read(record),
        };
        record.set_position(position + ty.getSizeInBytes() as u64);
        Ok(value)
    }

    /// A sufficiently large destination is updated in place. If no missing
    /// sentinel occurs, the result also retains any unused destination tail.
    /// The caller can inspect partial destination updates after truncation.
    pub fn decodeIntArray(
        &mut self,
        size: i32,
        ty: Type,
        maybeDest: Option<&mut [i32]>,
    ) -> Result<Option<Vec<i32>>, Error> {
        if size == 0 {
            return Ok(None);
        }
        let first = self.decodeInt(ty)?;
        if first == ty.getMissingBytes() {
            for _ in 1..size {
                self.decodeInt(ty)?;
            }
            return Ok(None);
        }
        if size < 0 {
            return Err(Error::new(
                "java.lang.NegativeArraySizeException",
                size.to_string(),
            ));
        }
        let n = size as usize;
        let mut dest = maybeDest.filter(|v| v.len() >= n);
        let mut result = Vec::new();
        let mut truncated = false;
        for i in 0..n {
            let value = if i == 0 { first } else { self.decodeInt(ty)? };
            if !truncated {
                if let Some(output) = &mut dest {
                    output[i] = value;
                }
                if value == ty.getMissingBytes() {
                    truncated = true;
                } else {
                    result.push(value);
                }
            }
        }
        if !truncated {
            if let Some(output) = dest {
                result.extend_from_slice(&output[n..]);
            }
        }
        Ok(Some(result))
    }
    pub fn decodeIntArrayWithDescriptor(
        &mut self,
        descriptor: u8,
        size: i32,
    ) -> Result<Option<Vec<i32>>, Error> {
        let ty = Utils::decodeType(descriptor)?;
        if size == 0 {
            return Ok(None);
        }
        self.decodeIntArray(size,ty.ok_or_else(||Error::null("Cannot invoke \"htsjdk.variant.bcf2.BCF2Type.read(java.io.InputStream)\" because \"type\" is null"))?,None)
    }
    pub fn readBlockSize(&self, stream: &mut (impl Read + ?Sized)) -> Result<i32, Error> {
        Type::INT32.read(stream)
    }
    pub fn readTypeDescriptor(&mut self) -> Result<u8, Error> {
        Ok(Utils::readByte(self.input()?)? as u8)
    }
}
