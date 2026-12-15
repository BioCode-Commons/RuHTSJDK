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

//! Shared behavior for SAM header lines. Attributes retain insertion order,
//! while equality and Java map hashes are independent of that order.
#![allow(non_snake_case)]

use super::{util::TupleElement, SAMTag};
use std::fmt;

/// Mandatory fields such as ID, SN and LN are separate from the attribute
/// map. Passing None removes an attribute. A later insertion goes to the end.
pub trait AbstractSAMHeaderRecord {
    fn getAttributes(&self) -> &[(String, String)];
    fn setAttribute(&mut self, key: &str, value: Option<&str>);
    fn getStandardTags(&self) -> &'static [&'static str];
    fn getSAMString(&self) -> String;

    fn getAttribute(&self, key: &str) -> Option<&str> {
        lookup(self.getAttributes(), key)
    }
    fn setTagAttribute(&mut self, tag: SAMTag, value: Option<&str>) {
        self.setAttribute(tag.name(), value);
    }
    fn setObjectAttribute(&mut self, key: &str, value: Option<&dyn fmt::Display>) {
        self.setAttribute(key, value.map(ToString::to_string).as_deref());
    }
    fn getId(&self) -> Result<Option<&str>, String> {
        let name = std::any::type_name::<Self>()
            .rsplit("::")
            .next()
            .unwrap_or_default();
        Err(format!(
            "Method not implemented for: class htsjdk.samtools.{name}"
        ))
    }
    fn attributesEqual(&self, other: &dyn AbstractSAMHeaderRecord) -> bool {
        equal(self.getAttributes(), other.getAttributes())
    }
    fn attributesHashCode(&self) -> i32 {
        self.getAttributes()
            .iter()
            .fold(0i32, |total, (key, value)| {
                total.wrapping_add(key.javaHashCode() ^ value.javaHashCode())
            })
    }
}

fn lookup<'a>(attributes: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, value)| value.as_str())
}

fn equal(a: &[(String, String)], b: &[(String, String)]) -> bool {
    a.len() == b.len() && a.iter().all(|(k, v)| lookup(b, k) == Some(v.as_str()))
}

#[derive(Clone, Debug, Default, Eq)]
pub(super) struct Attributes(Vec<(String, String)>);
impl PartialEq for Attributes {
    fn eq(&self, other: &Self) -> bool {
        equal(&self.0, &other.0)
    }
}
impl Attributes {
    pub(super) fn entries(&self) -> &[(String, String)] {
        &self.0
    }
    pub(super) fn entries_mut(&mut self) -> impl Iterator<Item = (&str, &mut String)> {
        self.0.iter_mut().map(|(k, v)| (k.as_str(), v))
    }
    pub(super) fn get(&self, key: &str) -> Option<&str> {
        lookup(&self.0, key)
    }
    pub(super) fn set(&mut self, key: &str, value: Option<&str>) {
        match (self.0.iter().position(|(k, _)| k == key), value) {
            (Some(i), Some(v)) => self.0[i].1 = v.to_owned(),
            (Some(i), None) => {
                self.0.remove(i);
            }
            (None, Some(v)) => self.0.push((key.to_owned(), v.to_owned())),
            (None, None) => {}
        }
    }
    pub(super) fn line(&self, mut prefix: String) -> String {
        for (key, value) in &self.0 {
            prefix.push('\t');
            prefix.push_str(key);
            prefix.push(':');
            prefix.push_str(value);
        }
        prefix
    }
}
impl fmt::Display for Attributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (i, (key, value)) in self.0.iter().enumerate() {
            if i != 0 {
                f.write_str(", ")?;
            }
            write!(f, "{key}={value}")?;
        }
        f.write_str("}")
    }
}

// Keep the Java entry points available without importing the trait.
// Mutable entry access exposes values only, so keys stay unique.
macro_rules! header_record {
    ($record:ident $(, $id:ident)?) => {
        impl $record {
            pub fn getAttributes(&self) -> &[(String,String)] { self.attributes.entries() }
            pub fn getAttributesMut(&mut self) -> impl Iterator<Item=(&str,&mut String)> {
                self.attributes.entries_mut()
            }
            pub fn getAttribute(&self, key:&str) -> Option<&str> { self.attributes.get(key) }
            pub fn setAttribute(&mut self,key:&str,value:Option<&str>) { self.attributes.set(key,value); }
            pub fn setTagAttribute(&mut self,tag:super::SAMTag,value:Option<&str>) {
                self.setAttribute(tag.name(),value);
            }
            pub fn setObjectAttribute(&mut self,key:&str,value:Option<&dyn std::fmt::Display>) {
                super::AbstractSAMHeaderRecord::setObjectAttribute(self,key,value);
            }
            pub fn getStandardTags(&self) -> &'static [&'static str] { Self::STANDARD_TAGS }
            pub fn equals(&self,other:&Self) -> bool { self==other }
            pub fn toString(&self)->String { self.to_string() }
        }
        impl super::AbstractSAMHeaderRecord for $record {
            fn getAttributes(&self) -> &[(String,String)] { Self::getAttributes(self) }
            fn setAttribute(&mut self,key:&str,value:Option<&str>) { Self::setAttribute(self,key,value); }
            fn getStandardTags(&self) -> &'static [&'static str] { Self::STANDARD_TAGS }
            fn getSAMString(&self)->String { Self::getSAMString(self) }
            $(fn getId(&self)->Result<Option<&str>,String> { Ok(self.$id()) })?
        }
    };
}
pub(super) use header_record;

macro_rules! attribute {
    ($get:ident,$set:ident,$tag:ident) => {
        pub fn $get(&self) -> Option<&str> {
            self.getAttribute(Self::$tag)
        }
        pub fn $set(&mut self, value: Option<&str>) {
            self.setAttribute(Self::$tag, value);
        }
    };
}
pub(super) use attribute;
