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

//! ID-based headers with optional extra fields and insertion-ordered encoding.
#![allow(non_snake_case)]
use super::{
    VCFHeaderFields, VCFHeaderLine, VCFHeaderLineError as Error, VCFHeaderLineTranslator,
    VCFHeaderVersion, VCFIDHeaderLine,
};
use crate::htsjdk::samtools::util::{JavaComparable, TupleElement};
use std::{any::Any, fmt, ops::Deref};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFSimpleHeaderLine {
    base: VCFHeaderLine,
    name: String,
    fields: VCFHeaderFields,
}
impl VCFSimpleHeaderLine {
    pub const ID_ATTRIBUTE: &'static str = "ID";
    pub const DESCRIPTION_ATTRIBUTE: &'static str = "Description";
    pub fn new(key: &str, name: &str, description: &str) -> Result<Self, Error> {
        Self::withOptionalDescription(key, Some(name), Some(description))
    }
    pub fn withOptionalDescription(
        key: &str,
        name: Option<&str>,
        description: Option<&str>,
    ) -> Result<Self, Error> {
        let mut fields = VCFHeaderFields::new();
        fields.insertOptional(Self::DESCRIPTION_ATTRIBUTE, description.map(str::to_owned));
        Self::initialize(key, name.map(str::to_owned), fields)
    }
    pub fn parse(
        line: &str,
        version: VCFHeaderVersion,
        key: &str,
        expectedTagOrdering: Option<&[&str]>,
    ) -> Result<Self, Error> {
        Self::parseWithRecommended(line, version, key, expectedTagOrdering, &[])
    }
    /// Use Java ArrayList bounds semantics for the expected-tag sequence.
    pub fn parseWithArrayList(
        line: &str,
        version: VCFHeaderVersion,
        key: &str,
        expectedTagOrdering: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Self, Error> {
        let fields = VCFHeaderLineTranslator::parseLineWithArrayList(
            version,
            line,
            expectedTagOrdering,
            recommendedTags,
        )?;
        Self::fromFields(key, fields)
    }

    pub fn parseWithRecommended(
        line: &str,
        version: VCFHeaderVersion,
        key: &str,
        expectedTagOrdering: Option<&[&str]>,
        recommendedTags: &[&str],
    ) -> Result<Self, Error> {
        let fields = VCFHeaderLineTranslator::parseLineWithRecommended(
            version,
            line,
            expectedTagOrdering,
            recommendedTags,
        )?;
        Self::fromFields(key, fields)
    }
    pub fn fromFields(key: &str, fields: VCFHeaderFields) -> Result<Self, Error> {
        let name = fields.get(Self::ID_ATTRIBUTE).map(str::to_owned);
        Self::initialize(key, name, fields)
    }
    fn initialize(key: &str, name: Option<String>, fields: VCFHeaderFields) -> Result<Self, Error> {
        let base = VCFHeaderLine::new(key, "")?;
        if name.is_none() || fields.is_empty() {
            return Err(Error::IllegalArgument(format!(
                "Invalid VCFSimpleHeaderLine: key={key} name={}",
                name.as_deref().unwrap_or("null")
            )));
        }
        let name = name.unwrap_or_default();
        VCFHeaderLine::validate(&name, "ID")?;
        Ok(Self { base, name, fields })
    }
    pub fn getGenericFieldValue(&self, key: &str) -> Option<&str> {
        self.fields.get(key)
    }
    pub fn getGenericFields(&self) -> &VCFHeaderFields {
        &self.fields
    }
    pub fn getID(&self) -> &str {
        &self.name
    }
    pub fn toStringEncoding(&self) -> Result<String, Error> {
        let mut fields = VCFHeaderFields::new();
        fields.insert(Self::ID_ATTRIBUTE, &self.name);
        fields.putAll(&self.fields);
        Ok(format!(
            "{}={}",
            self.getKey(),
            VCFHeaderLine::toStringEncoding(&fields)?
        ))
    }
    /// Use this fallible method for serialization. A null generic field
    /// raises an InternalCodecException at encoding time.
    pub fn toString(&self) -> Result<String, Error> {
        self.toStringEncoding()
    }
    pub fn equals(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<Self>() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        self.base
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(self.name.javaHashCode())
            .wrapping_mul(31)
            .wrapping_add(self.fields.hashCode())
    }
    pub fn compareTo(&self, other: &(impl fmt::Display + ?Sized)) -> i32 {
        self.to_string().javaCompareTo(&other.to_string())
    }
}
impl VCFIDHeaderLine for VCFSimpleHeaderLine {
    fn getID(&self) -> &str {
        &self.name
    }
}
impl Deref for VCFSimpleHeaderLine {
    type Target = VCFHeaderLine;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl fmt::Display for VCFSimpleHeaderLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.toStringEncoding() {
            Ok(s) => f.write_str(&s),
            Err(e) => fmt::Display::fmt(&e, f),
        }
    }
}

// The subtype's own equality check is important. A filter and a simple line
// with identical fields have different Java runtime classes.
macro_rules! simple_header {
    ($ty:ident) => {
        impl $ty {
            pub fn equals(&self, other: &dyn std::any::Any) -> bool {
                other.downcast_ref::<Self>() == Some(self)
            }
        }
        impl std::ops::Deref for $ty {
            type Target = super::VCFSimpleHeaderLine;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }
        impl super::VCFIDHeaderLine for $ty {
            fn getID(&self) -> &str {
                self.0.getID()
            }
        }
        impl std::fmt::Display for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }
    };
}
pub(super) use simple_header;
