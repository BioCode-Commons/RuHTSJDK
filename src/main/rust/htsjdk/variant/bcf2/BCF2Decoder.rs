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
    samtools::util::{decode_utf8, heap_limit},
    variant::variantcontext::VariantAttribute as Value,
};
use std::io::{self, Cursor, Read};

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
    fn validate_read(actual: u64, attempts: i32, expected: i32) -> Result<(), Error> {
        if (actual as i64) < i64::from(expected) {
            return Err(Error::tribble(format!("Failed to read next complete record: expected {expected} bytes but read only {actual} after {attempts} iterations")));
        }
        Ok(())
    }
    pub fn readNextBlock(
        &mut self,
        blockSizeInBytes: i32,
        stream: &mut (impl Read + ?Sized),
    ) -> Result<(), Error> {
        if blockSizeInBytes < 0 {
            return Err(Error::tribble(format!(
                "Invalid block size {blockSizeInBytes}"
            )));
        }
        heap_limit::check(blockSizeInBytes as usize)
            .map_err(|e| Error::new("java.lang.OutOfMemoryError", e.to_string()))?;
        // A damaged length must not reserve a huge buffer before data arrive.
        let mut bytes = Vec::with_capacity((blockSizeInBytes as usize).min(8192));
        let mut limited = Read::take(stream, blockSizeInBytes as u64);
        limited
            .read_to_end(&mut bytes)
            .map_err(|_| Error::tribble("I/O error while reading BCF2 file"))?;
        // The upstream iteration counter is initialized but never advanced.
        Self::validate_read(bytes.len() as u64, 0, blockSizeInBytes)?;
        self.setRecordBytes(bytes);
        Ok(())
    }
    pub fn skipNextBlock(
        &mut self,
        blockSizeInBytes: i32,
        stream: &mut (impl Read + ?Sized),
    ) -> Result<(), Error> {
        let mut limited = Read::take(stream, blockSizeInBytes.max(0) as u64);
        let skipped = io::copy(&mut limited, &mut io::sink())
            .map_err(|_| Error::tribble("I/O error while reading BCF2 file"))?;
        Self::validate_read(skipped, 1, blockSizeInBytes)?;
        self.record = None;
        Ok(())
    }
    pub fn getRecordBytes(&self) -> Option<&[u8]> {
        self.record.as_ref().map(|r| r.get_ref().as_slice())
    }
    pub(super) fn take_bytes(&mut self) -> Vec<u8> {
        self.record.take().expect("block just read").into_inner()
    }
    pub(super) fn remaining(&self) -> &[u8] {
        let Some(r) = &self.record else { return &[] };
        &r.get_ref()[r.position() as usize..]
    }
    pub(super) fn advance(&mut self, count: usize) {
        let r = self.record.as_mut().expect("block just read");
        r.set_position(r.position() + count as u64);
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
    pub fn decodeTypedValue(&mut self) -> Result<Value, Error> {
        let descriptor = self.readTypeDescriptor()?;
        self.decodeTypedValueWithDescriptor(descriptor)
    }
    pub fn decodeTypedValueWithDescriptor(&mut self, descriptor: u8) -> Result<Value, Error> {
        let size = self.decodeNumberOfElements(descriptor)?;
        self.decodeTypedValueWithSize(descriptor, size)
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
    #[inline]
    pub fn decodeInt(&mut self, ty: Type) -> Result<i32, Error> {
        if ty.isMissingType() {
            return Err(Error::argument("Cannot read MISSING type"));
        }
        // Leave incomplete values to the byte reader, including its 0xff at EOF.
        let input = self.input()?;
        let start = input.position() as usize;
        let size = ty.getSizeInBytes() as usize;
        let Some(bytes) = input.get_ref().get(start..start + size) else {
            return ty.read(input);
        };
        let value = match bytes {
            [a] => i32::from(*a as i8),
            [a, b] => i32::from(i16::from_le_bytes([*a, *b])),
            [a, b, c, d] => i32::from_le_bytes([*a, *b, *c, *d]),
            _ => unreachable!(),
        };
        input.set_position((start + size) as u64);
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
        let input = self.input()?;
        let start = input.position() as usize;
        let Some(&byte) = input.get_ref().get(start) else {
            return Ok(0xff);
        };
        input.set_position((start + 1) as u64);
        Ok(byte)
    }
}
