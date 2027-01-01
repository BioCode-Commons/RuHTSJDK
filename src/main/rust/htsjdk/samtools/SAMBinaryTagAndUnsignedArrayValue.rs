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

//! Validated unsigned integer-array tag. Conversion to the shared node
//! representation preserves the unsigned flag during insertion and copying.
#![allow(non_snake_case)]

use super::{SAMBinaryTagAndValue, SAMTag, SAMTagValue};
use std::ops::Deref;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SAMBinaryTagAndUnsignedArrayValue(SAMBinaryTagAndValue);
impl SAMBinaryTagAndUnsignedArrayValue {
    pub fn new(tag: i16, value: impl Into<SAMTagValue>) -> Result<Self, String> {
        Self::fromOptionalValue(tag, Some(value.into()))
    }
    pub(crate) fn fromOptionalValue(tag: i16, value: Option<SAMTagValue>) -> Result<Self, String> {
        let value = value.ok_or("SAMBinaryTagAndValue value may not be null")?;
        if !SAMBinaryTagAndValue::isAllowedAttributeValue(&value) {
            return Err(format!(
                "Attribute type class {} not supported. Tag: {}",
                value.className(),
                SAMTag::makeStringTag(tag)?
            ));
        }
        if !matches!(
            value,
            SAMTagValue::ByteArray(_) | SAMTagValue::ShortArray(_) | SAMTagValue::IntArray(_)
        ) {
            return Err(format!(
                "Attribute type class {} cannot be encoded as an unsigned array. Tag: {}",
                value.className(),
                SAMTag::makeStringTag(tag)?
            ));
        }
        Ok(Self(SAMBinaryTagAndValue::decoded(tag, value, true)))
    }
    pub(crate) fn intoTag(self) -> SAMBinaryTagAndValue {
        self.0
    }
}
impl From<SAMBinaryTagAndUnsignedArrayValue> for SAMBinaryTagAndValue {
    fn from(value: SAMBinaryTagAndUnsignedArrayValue) -> Self {
        value.intoTag()
    }
}
impl Deref for SAMBinaryTagAndUnsignedArrayValue {
    type Target = SAMBinaryTagAndValue;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
