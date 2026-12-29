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

//! BCF typed descriptors and untyped payloads. Java's Object overloads map
//! to VariantAttribute. Use encodeRawChar for a boxed byte, which has no
//! separate VCF attribute representation.
#![allow(non_snake_case)]
use super::super::VariantAttribute as Value;
use crate::htsjdk::variant::bcf2::{BCF2Error as Error, BCF2Type as Type, BCF2Utils as Utils};

pub struct BCF2Encoder {
    bytes: Vec<u8>,
}
impl Default for BCF2Encoder {
    fn default() -> Self {
        Self::new()
    }
}
impl BCF2Encoder {
    pub const WRITE_BUFFER_INITIAL_SIZE: i32 = 16384;
    pub fn new() -> Self {
        Self {
            bytes: Vec::with_capacity(Self::WRITE_BUFFER_INITIAL_SIZE as usize),
        }
    }
    /// Return a snapshot and reset, retaining capacity for the next record.
    pub fn getRecordBytes(&mut self) -> Vec<u8> {
        let bytes = self.bytes.clone();
        self.bytes.clear();
        bytes
    }
    // The writer owns this encoder exclusively. It can write both sections
    // before clearing the same allocation, without taking two snapshots.
    pub(super) fn pending_record(&mut self) -> &mut Vec<u8> {
        &mut self.bytes
    }
    pub fn encodeTypedMissing(&mut self, ty: Type) -> Result<(), Error> {
        self.encodeType(0, ty)
    }
    pub fn encodeTyped(&mut self, value: &Value, ty: Type) -> Result<(), Error> {
        match value {
            Value::Null => return self.encodeTypedMissing(ty),
            Value::List(values) => return self.encodeTypedList(values, ty),
            _ => {}
        }
        match (ty, value) {
            (Type::MISSING, _) => Err(Error::argument(format!("Illegal type encountered {ty}"))),
            (Type::FLOAT, Value::Double(x)) => self.encodeTypedFloat(*x),
            (Type::CHAR, Value::String(x)) => self.encodeTypedString(x),
            (Type::CHAR, Value::Missing) => self.encodeTypedString("."),
            (ty, Value::Integer(x)) if ty.isIntegerType() => self.encodeTypedIntWithType(*x, ty),
            _ => {
                let expected = match ty {
                    Type::FLOAT => "java.lang.Double",
                    Type::CHAR => "java.lang.String",
                    _ => "java.lang.Integer",
                };
                let original = value.java_class();
                let module = if original.starts_with("java.") {
                    format!(
                        "{original} and {expected} are in module java.base of loader 'bootstrap'"
                    )
                } else {
                    format!("{original} is in unnamed module of loader 'app'; {expected} is in module java.base of loader 'bootstrap'")
                };
                Err(Error::new(
                    "java.lang.ClassCastException",
                    format!("class {original} cannot be cast to class {expected} ({module})"),
                ))
            }
        }
    }
    pub fn encodeTypedInt(&mut self, v: i32) -> Result<(), Error> {
        self.encodeTypedIntWithType(v, Utils::determineIntegerType(v)?)
    }
    pub fn encodeTypedIntWithType(&mut self, v: i32, ty: Type) -> Result<(), Error> {
        self.encodeType(1, ty)?;
        self.encodeRawInt(v, ty)
    }
    pub fn encodeTypedString(&mut self, s: impl AsRef<[u8]>) -> Result<(), Error> {
        let bytes = s.as_ref();
        self.encodeType(bytes.len() as i32, Type::CHAR)?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    pub fn encodeTypedBytes(&mut self, s: Option<&[u8]>) -> Result<(), Error> {
        self.encodeTypedString(s.unwrap_or_default())
    }
    pub fn encodeTypedFloat(&mut self, d: f64) -> Result<(), Error> {
        self.encodeType(1, Type::FLOAT)?;
        self.encodeRawFloat(d)
    }
    pub fn encodeTypedList(&mut self, values: &[Value], ty: Type) -> Result<(), Error> {
        if ty == Type::CHAR && !values.is_empty() {
            let strings = values
                .iter()
                .map(|value| {
                    if matches!(value, Value::Null) {
                        Ok(None)
                    } else {
                        value
                            .string_cast()
                            .map(Some)
                            .map_err(|e| Error::new(e.className(), e.getMessage()))
                    }
                })
                .collect::<Result<Vec<_>, _>>()?;
            return self.encodeTypedString(
                Utils::collapseNullableStringList(&strings).unwrap_or_default(),
            );
        }
        self.encodeType(values.len() as i32, ty)?;
        self.encodeRawValues(values, ty)
    }
    pub fn encodeRawValues(&mut self, values: &[Value], ty: Type) -> Result<(), Error> {
        for value in values {
            self.encodeRawValue(value, ty)?;
        }
        Ok(())
    }
    pub fn encodeRawValue(&mut self, value: &Value, ty: Type) -> Result<(), Error> {
        match (ty, value) {
            (_, Value::Null) => self.encodeRawMissingValue(ty),
            (Type::MISSING, _) => Err(Error::argument(format!("Illegal type encountered {ty}"))),
            (Type::FLOAT, Value::Double(n)) => self.encodeRawFloat(*n),
            (ty, Value::Integer(n)) if ty.isIntegerType() => self.encodeRawInt(*n, ty),
            _ => Err(Error::new(
                "java.lang.ClassCastException",
                format!("BUG: invalid type cast to {ty} from {value}"),
            )),
        }
    }
    pub fn encodeRawMissingValue(&mut self, ty: Type) -> Result<(), Error> {
        self.encodeRawBytes(ty.getMissingBytes(), ty)
    }
    pub fn encodeRawMissingValues(&mut self, size: i32, ty: Type) -> Result<(), Error> {
        for _ in 0..size {
            self.encodeRawMissingValue(ty)?;
        }
        Ok(())
    }
    pub fn encodeRawChar(&mut self, c: u8) {
        self.bytes.push(c);
    }
    pub fn encodeRawFloat(&mut self, value: f64) -> Result<(), Error> {
        // Float.floatToIntBits canonicalizes all NaNs.
        let bits = if value.is_nan() {
            0x7fc00000
        } else {
            (value as f32).to_bits()
        };
        self.encodeRawBytes(bits as i32, Type::FLOAT)
    }
    pub fn encodeType(&mut self, size: i32, ty: Type) -> Result<(), Error> {
        if size <= Utils::MAX_INLINE_ELEMENTS {
            self.bytes.push(Utils::encodeTypeDescriptor(size, ty));
        } else {
            self.bytes.push(Utils::encodeTypeDescriptor(
                Utils::OVERFLOW_ELEMENT_MARKER,
                ty,
            ));
            self.encodeTypedInt(size)?;
        }
        Ok(())
    }
    pub fn encodeRawInt(&mut self, value: i32, ty: Type) -> Result<(), Error> {
        self.encodeRawBytes(value, ty)
    }
    pub fn encodeRawBytes(&mut self, value: i32, ty: Type) -> Result<(), Error> {
        ty.write(value, &mut self.bytes)
    }
    pub fn encodeRawString(&mut self, s: &str, sizeToWrite: i32) {
        let n = sizeToWrite.max(0) as usize;
        let bytes = s.as_bytes();
        let keep = bytes.len().min(n);
        self.bytes.extend_from_slice(&bytes[..keep]);
        self.bytes.resize(self.bytes.len() + n - keep, 0);
    }
    pub fn encode(&mut self, value: &Value) -> Result<Type, Error> {
        if matches!(value, Value::Null) {
            return Err(Error::argument(
                "Generic encode cannot deal with null values",
            ));
        }
        let target = if let Value::List(items) = value {
            items.first().ok_or_else(|| {
                Error::new(
                    "java.lang.IndexOutOfBoundsException",
                    "Index 0 out of bounds for length 0",
                )
            })?
        } else {
            value
        };
        let ty = Self::determine_type(target)?;
        self.encodeTyped(value, ty)?;
        Ok(ty)
    }
    fn determine_type(arg: &Value) -> Result<Type, Error> {
        let target = if let Value::List(items) = arg {
            items.first().ok_or_else(|| {
                Error::new(
                    "java.lang.IndexOutOfBoundsException",
                    "Index 0 out of bounds for length 0",
                )
            })?
        } else {
            arg
        };
        match target {
            Value::Integer(n) => Utils::determineIntegerType(*n),
            Value::String(_) | Value::Missing => Ok(Type::CHAR),
            Value::Double(_) => Ok(Type::FLOAT),
            _ => {
                if matches!(arg, Value::Null) {
                    return Err(Error::null(
                        "Cannot invoke \"Object.getClass()\" because \"arg\" is null",
                    ));
                }
                let class = match arg {
                    Value::Integers(_) => "int[]",
                    Value::Doubles(_) => "double[]",
                    _ => arg
                        .java_class()
                        .rsplit(['.', '$'])
                        .next()
                        .unwrap_or_default(),
                };
                Err(Error::argument(format!(
                    "No native encoding for Object of type {class}"
                )))
            }
        }
    }
}
