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

//! Dictionary keys, value cardinality and BCF2 wire types for INFO and FORMAT.
#![allow(non_snake_case)]

use super::{
    super::{
        GenotypeError, GenotypesContextError, Stored, VariantAttribute as Value, VariantContext,
        VariantContextError,
    },
    BCF2Encoder,
};
use crate::htsjdk::variant::{
    bcf2::{BCF2Error as Error, BCF2Type as Type, BCF2Utils as Utils},
    vcf::{VCFCompoundHeaderLine, VCFHeaderLineCount as Count, VCFHeaderLineError},
};
use std::{borrow::Cow, collections::HashMap, fmt};

impl From<VCFHeaderLineError> for Error {
    fn from(e: VCFHeaderLineError) -> Self {
        Self::new(e.className(), e.getMessage())
    }
}
impl From<GenotypesContextError> for Error {
    fn from(e: GenotypesContextError) -> Self {
        VariantContextError::from(e).into()
    }
}
impl From<GenotypeError> for Error {
    fn from(e: GenotypeError) -> Self {
        Self::new(e.className(), e.getMessage())
    }
}

/// The six concrete nested BCF2FieldEncoder classes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BCF2FieldEncoderKind {
    StringOrCharacter,
    Flag,
    Float,
    IntArray,
    AtomicInt,
    GenericInts,
}
use BCF2FieldEncoderKind as Kind;

#[derive(Clone)]
pub struct BCF2FieldEncoder {
    line: VCFCompoundHeaderLine,
    kind: Kind,
    offset: i32,
    offset_type: Type,
}
impl fmt::Display for BCF2FieldEncoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "BCF2FieldEncoder for {} with count {} encoded with {:?}",
            self.getField(),
            self.getCountType(),
            self.kind
        )
    }
}

impl BCF2FieldEncoder {
    pub fn new(
        line: &VCFCompoundHeaderLine,
        dictionary: &HashMap<String, i32>,
        kind: Kind,
    ) -> Result<Self, Error> {
        let field = line.getID();
        let &offset = dictionary.get(field).ok_or_else(|| {
            Error::new(
                "java.lang.IllegalStateException",
                format!("Format error: could not find string {field} in header as required by BCF"),
            )
        })?;
        let offset_type = Utils::determineIntegerType(offset)?;
        if kind == Kind::Flag && (!line.isFixedCount() || line.getCount()? != 0) {
            return Err(Error::new(
                "java.lang.IllegalStateException",
                format!("Flag encoder only supports atomic flags for field {field}"),
            ));
        }
        Ok(Self {
            line: line.clone(),
            kind,
            offset,
            offset_type,
        })
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn getField(&self) -> &str {
        self.line.getID()
    }
    pub fn writeFieldKey(&self, encoder: &mut BCF2Encoder) -> Result<(), Error> {
        encoder.encodeTypedIntWithType(self.offset, self.offset_type)
    }
    pub fn getCountType(&self) -> Count {
        self.line.getCountType()
    }
    pub fn hasConstantNumElements(&self) -> bool {
        self.kind != Kind::StringOrCharacter && self.getCountType() == Count::INTEGER
    }
    pub fn hasValueDeterminedNumElements(&self) -> bool {
        self.kind == Kind::StringOrCharacter || self.getCountType() == Count::UNBOUNDED
    }
    pub fn hasContextDeterminedNumElements(&self) -> bool {
        !self.hasConstantNumElements() && !self.hasValueDeterminedNumElements()
    }
    pub fn numElements(&self) -> Result<i32, Error> {
        if self.kind == Kind::Flag {
            Ok(1)
        } else {
            Ok(self.line.getCount()?)
        }
    }
    pub fn numElementsFromValue(&self, value: &Value) -> Result<i32, Error> {
        if matches!(value, Value::Null) {
            return Ok(0);
        }
        match self.kind {
            Kind::StringOrCharacter => Ok(java_length(&string_value(value)?)),
            Kind::IntArray => Ok(array(value)?.len() as i32),
            _ => Ok(match value {
                Value::List(v) => v.len() as i32,
                Value::Alleles(v) => v.len() as i32,
                _ => 1,
            }),
        }
    }
    pub fn numElementsForContext(&self, vc: &VariantContext) -> Result<i32, Error> {
        Ok(self.line.getCountForVariantContext(vc)?)
    }
    pub fn numElementsFor(&self, vc: &VariantContext, value: &Value) -> Result<i32, Error> {
        if self.hasConstantNumElements() {
            self.numElements()
        } else if self.hasContextDeterminedNumElements() {
            self.numElementsForContext(vc)
        } else {
            self.numElementsFromValue(value)
        }
    }
    pub fn isStaticallyTyped(&self) -> bool {
        self.getStaticType().is_some()
    }
    pub fn isDynamicallyTyped(&self) -> bool {
        self.getStaticType().is_none()
    }
    pub fn getType(&self, value: &Value) -> Result<Type, Error> {
        self.getStaticType()
            .map_or_else(|| self.getDynamicType(value), Ok)
    }
    pub fn getStaticType(&self) -> Option<Type> {
        match self.kind {
            Kind::StringOrCharacter => Some(Type::CHAR),
            Kind::Flag => Some(Type::INT8),
            Kind::Float => Some(Type::FLOAT),
            _ => None,
        }
    }
    pub fn getDynamicType(&self, value: &Value) -> Result<Type, Error> {
        if self.isStaticallyTyped() {
            return Err(Error::new(
                "java.lang.IllegalStateException",
                format!(
                    "BUG: cannot get dynamic type for statically typed BCF2 field {}",
                    self.getField()
                ),
            ));
        }
        if matches!(value, Value::Null) {
            return Ok(Type::INT8);
        }
        match self.kind {
            Kind::IntArray => Utils::determineIntegerTypeArray(array(value)?),
            Kind::AtomicInt => Utils::determineIntegerType(Self::integer(value)?),
            _ => {
                let mut ty = Type::INT8;
                for item in Utils::toList(value) {
                    if item == Value::Null {
                        return Err(Error::null("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"java.util.Iterator.next()\" is null"));
                    }
                    ty = ty.max(Utils::determineIntegerType(Self::integer(&item)?)?);
                    if ty == Type::INT32 {
                        break;
                    }
                }
                Ok(ty)
            }
        }
    }
    pub(super) fn integer(value: &Value) -> Result<i32, Error> {
        if let Value::Integer(n) = value {
            Ok(*n)
        } else {
            Err(cast(value, "java.lang.Integer"))
        }
    }
    // Equivalence: EQH-INFO-BCF
    /// The type, number and bytes of an INFO text, which `numElementsFor` and `encodeValue`
    /// would both work out. The number of elements is the length of the text.
    pub(super) fn encode_site_text(
        &self,
        encoder: &mut BCF2Encoder,
        value: Stored<'_>,
    ) -> Result<(), Error> {
        let (prefix, text) = match value {
            // The list of its parts is written with a comma before each of them.
            Stored::Text(text) if text.contains(',') => (",", Cow::Borrowed(text)),
            Stored::Text(text) => ("", Cow::Borrowed(text)),
            Stored::Value(value) => ("", string_value(value)?),
        };
        let first = prefix.len() as i32;
        let length = java_length(&text);
        encoder.encodeType(first + length, Type::CHAR)?;
        encoder.encodeRawString(prefix, first);
        encoder.encodeRawString(&text, length);
        Ok(())
    }
    pub fn encodeValue(
        &self,
        encoder: &mut BCF2Encoder,
        value: &Value,
        ty: Type,
        minValues: i32,
    ) -> Result<(), Error> {
        let mut count = 0;
        match self.kind {
            Kind::StringOrCharacter => {
                let text = string_value(value)?;
                encoder.encodeRawString(&text, minValues.max(java_length(&text)));
                return Ok(());
            }
            Kind::Flag => return encoder.encodeRawBytes(1, Type::INT8),
            Kind::IntArray => {
                for &n in array(value)? {
                    encoder.encodeRawInt(n, ty)?;
                    count += 1
                }
            }
            Kind::AtomicInt => {
                if !matches!(value, Value::Null) {
                    encoder.encodeRawInt(Self::integer(value)?, ty)?;
                    count = 1
                }
            }
            Kind::Float if self.hasConstantNumElements() && self.numElements()? == 1 => {
                if !matches!(value, Value::Null) {
                    encoder.encodeRawFloat(double(value)?)?;
                    count = 1
                }
            }
            Kind::Float | Kind::GenericInts => {
                for item in Utils::toList(value) {
                    if matches!(item, Value::Null) {
                        continue;
                    }
                    if self.kind == Kind::Float {
                        encoder.encodeRawFloat(double(&item)?)?
                    } else {
                        encoder.encodeRawInt(Self::integer(&item)?, ty)?
                    }
                    count += 1;
                }
            }
        }
        encoder.encodeRawMissingValues(minValues.saturating_sub(count), ty)
    }
}
fn cast(value: &Value, expected: &str) -> Error {
    let original = value.java_class();
    let module = if original.starts_with("java.") {
        format!("{original} and {expected} are in module java.base of loader 'bootstrap'")
    } else {
        format!("{original} is in unnamed module of loader 'app'; {expected} is in module java.base of loader 'bootstrap'")
    };
    Error::new(
        "java.lang.ClassCastException",
        format!("class {original} cannot be cast to class {expected} ({module})"),
    )
}
fn array(value: &Value) -> Result<&[i32], Error> {
    match value {
        Value::Null => Ok(&[]),
        Value::Integers(v) => Ok(v),
        _ => Err(cast(value, "[I")),
    }
}
fn double(value: &Value) -> Result<f64, Error> {
    if let Value::Double(d) = value {
        Ok(*d)
    } else {
        Err(cast(value, "java.lang.Double"))
    }
}
/// The length of a String in Java.
fn java_length(text: &str) -> i32 {
    if text.is_ascii() {
        text.len() as i32
    } else {
        text.encode_utf16().count() as i32
    }
}
fn string_value(value: &Value) -> Result<Cow<'_, str>, Error> {
    match value {
        Value::Null => Ok(Cow::Borrowed("")),
        Value::List(items) => {
            let entries = items
                .iter()
                .map(|item| match item {
                    Value::Null => Ok(None),
                    _ => item.string_cast().map(Some),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Utils::collapseNullableStringList(&entries).map(Cow::Owned).ok_or_else(||Error::null("Cannot invoke \"String.length()\" because the return value of \"htsjdk.variant.variantcontext.writer.BCF2FieldEncoder$StringOrCharacter.javaStringToBCF2String(Object)\" is null"))
        }
        _ => Ok(Cow::Borrowed(value.string_cast()?)),
    }
}
