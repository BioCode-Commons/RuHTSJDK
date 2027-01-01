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

//! Header key/value pairs and ordered encoding of structured VCF metadata.
#![allow(non_snake_case, non_upper_case_globals)]
use crate::htsjdk::{
    samtools::{
        util::{JavaComparable, TupleElement},
        SAMException,
    },
    tribble::TribbleException,
};
use std::{any::Any, fmt};

#[derive(Debug)]
pub enum VCFHeaderLineError {
    IllegalArgument(String),
    NullPointer(String),
    ArrayIndexOutOfBounds(String),
    NumberFormat(String),
    Tribble(TribbleException),
    Sam(SAMException),
}
impl VCFHeaderLineError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::ArrayIndexOutOfBounds(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
            Self::Tribble(e) => e.getClassName(),
            Self::Sam(e) => e.getClassName(),
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for VCFHeaderLineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IllegalArgument(s)
            | Self::NullPointer(s)
            | Self::ArrayIndexOutOfBounds(s)
            | Self::NumberFormat(s) => f.write_str(s),
            Self::Tribble(e) => fmt::Display::fmt(e, f),
            Self::Sam(e) => fmt::Display::fmt(e, f),
        }
    }
}
impl std::error::Error for VCFHeaderLineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Tribble(e) => Some(e),
            Self::Sam(e) => Some(e),
            _ => None,
        }
    }
}
impl From<TribbleException> for VCFHeaderLineError {
    fn from(e: TribbleException) -> Self {
        Self::Tribble(e)
    }
}
impl From<SAMException> for VCFHeaderLineError {
    fn from(e: SAMException) -> Self {
        Self::Sam(e)
    }
}

/// A small insertion-ordered map. Replacing a key preserves its ordinal.
/// Equality and Java map hashing ignore insertion order.
#[derive(Default, Debug, Clone)]
pub struct VCFHeaderFields(Vec<(String, Option<String>)>);
impl VCFHeaderFields {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.insertOptional(key, Some(value.into()));
    }
    pub(crate) fn insertOptional(&mut self, key: impl Into<String>, value: Option<String>) {
        let key = key.into();
        if let Some((_, old)) = self.0.iter_mut().find(|(k, _)| k == &key) {
            *old = value;
        } else {
            self.0.push((key, value));
        }
    }
    pub fn containsKey(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| v.as_deref())
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, Option<&str>)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.as_deref()))
    }
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &str> {
        self.0.iter().map(|(k, _)| k.as_str())
    }
    pub fn putAll(&mut self, other: &Self) {
        for (key, value) in &other.0 {
            self.insertOptional(key.clone(), value.clone());
        }
    }
    pub fn hashCode(&self) -> i32 {
        self.0.iter().fold(0_i32, |hash, (k, v)| {
            hash.wrapping_add(k.javaHashCode() ^ v.javaHashCode())
        })
    }
}
impl<K: Into<String>, V: Into<String>> FromIterator<(K, V)> for VCFHeaderFields {
    fn from_iter<T: IntoIterator<Item = (K, V)>>(pairs: T) -> Self {
        let mut fields = Self::new();
        for (k, v) in pairs {
            fields.insert(k, v);
        }
        fields
    }
}
impl PartialEq for VCFHeaderFields {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.0.iter().all(|entry| other.0.contains(entry))
    }
}
impl Eq for VCFHeaderFields {}
impl fmt::Display for VCFHeaderFields {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (i, (key, value)) in self.iter().enumerate() {
            if i != 0 {
                f.write_str(", ")?;
            }
            write!(f, "{key}={}", value.unwrap_or("null"))?;
        }
        f.write_str("}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VCFHeaderLine {
    key: String,
    value: Option<String>,
}
impl VCFHeaderLine {
    pub const serialVersionUID: i64 = 1;
    pub const ALLOW_UNBOUND_DESCRIPTIONS: bool = true;
    pub const UNBOUND_DESCRIPTION: &'static str = "Not provided in original VCF header";
    pub fn new(
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<Self, VCFHeaderLineError> {
        Self::fromOptional(Some(key.into()), Some(value.into()))
    }
    pub fn fromOptional(
        key: Option<String>,
        value: Option<String>,
    ) -> Result<Self, VCFHeaderLineError> {
        let key = key.ok_or_else(|| {
            VCFHeaderLineError::IllegalArgument("VCFHeaderLine: key cannot be null".into())
        })?;
        Self::validate(&key, "key")?;
        Ok(Self { key, value })
    }
    pub(super) fn validate(text: &str, field: &str) -> Result<(), VCFHeaderLineError> {
        if text.contains(['<', '>']) {
            return Err(VCFHeaderLineError::IllegalArgument(format!(
                "VCFHeaderLine: {field} cannot contain angle brackets"
            )));
        }
        if text.contains('=') {
            return Err(VCFHeaderLineError::IllegalArgument(format!(
                "VCFHeaderLine: {field} cannot contain an equals sign"
            )));
        }
        Ok(())
    }
    pub fn getKey(&self) -> &str {
        &self.key
    }
    pub fn getValue(&self) -> Option<&str> {
        self.value.as_deref()
    }
    pub fn shouldBeAddedToDictionary(&self) -> bool {
        false
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
    pub fn equals(&self, other: &dyn Any) -> bool {
        other.downcast_ref::<Self>() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        self.key
            .javaHashCode()
            .wrapping_mul(31)
            .wrapping_add(self.value.javaHashCode())
    }
    pub fn compareTo(&self, other: &(impl fmt::Display + ?Sized)) -> i32 {
        self.to_string().javaCompareTo(&other.to_string())
    }
    pub fn isHeaderLine<'a>(line: impl Into<Option<&'a str>>) -> bool {
        line.into().is_some_and(|line| line.starts_with('#'))
    }
    // Compound lines know their field order and can use the same escaping
    // rules without first cloning every key and value into a temporary map.
    pub(super) fn append_field(text: &mut String, key: &str, value: &str) {
        text.push_str(key);
        text.push('=');
        if matches!(key, "Description" | "Source" | "Version") || value.contains([',', ' ']) {
            text.push('"');
            if value.contains('"') {
                // Match the original non-overlapping regex. The first quote
                // in a value has no preceding character to match.
                let mut chars = value.chars().peekable();
                while let Some(c) = chars.next() {
                    text.push(c);
                    if c != '\\' && chars.next_if_eq(&'"').is_some() {
                        text.push_str("\\\"");
                    }
                }
            } else {
                text.push_str(value);
            }
            text.push('"');
        } else {
            text.push_str(value);
        }
    }
    /// Java's static mapping overload. Supply values in output order.
    pub fn toStringEncoding(keyValues: &VCFHeaderFields) -> Result<String, VCFHeaderLineError> {
        let mut text = String::from("<");
        for (i, (key, value)) in keyValues.iter().enumerate() {
            let value = value.ok_or_else(|| {
                TribbleException::internalCodecException(format!(
                    "Header problem: unbound value at {key}=null from {keyValues}"
                ))
            })?;
            if i != 0 {
                text.push(',');
            }
            Self::append_field(&mut text, key, value);
        }
        text.push('>');
        Ok(text)
    }
}
impl fmt::Display for VCFHeaderLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}={}",
            self.key,
            self.value.as_deref().unwrap_or("null")
        )
    }
}
