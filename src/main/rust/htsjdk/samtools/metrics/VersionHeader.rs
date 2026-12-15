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

//! A tab-delimited item name and version for a metrics file.
#![allow(non_snake_case)]
use super::Header;
use crate::htsjdk::samtools::util::{StringUtil, TupleElement};
use std::fmt;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct VersionHeader {
    item: Option<String>,
    version: Option<String>,
}

impl VersionHeader {
    pub fn new() -> Self {
        Self::default()
    }
    /// Java String.split discards trailing empty fields. The first assignment
    /// takes effect even if the second field is missing.
    pub fn parse(&mut self, input: &str) -> Result<(), String> {
        let fields = input.trim_end_matches('\t');
        if !input.is_empty() && fields.is_empty() {
            return Err("Index 0 out of bounds for length 0".to_owned());
        }
        let mut fields = fields.split('\t');
        self.item = fields.next().map(str::to_owned);
        self.version = Some(
            fields
                .next()
                .ok_or_else(|| "Index 1 out of bounds for length 1".to_owned())?
                .to_owned(),
        );
        Ok(())
    }
    pub fn getVersionedItem(&self) -> Option<&str> {
        self.item.as_deref()
    }
    pub fn getVersionString(&self) -> Option<&str> {
        self.version.as_deref()
    }
    pub fn setVersionedItem(&mut self, value: &str) -> Result<(), String> {
        self.item = Some(StringUtil::assertCharactersNotInString(value, &['\t', '\n'])?.to_owned());
        Ok(())
    }
    pub fn setVersionString(&mut self, value: &str) -> Result<(), String> {
        self.version =
            Some(StringUtil::assertCharactersNotInString(value, &['\t', '\n'])?.to_owned());
        Ok(())
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        self.item
            .javaHashCode()
            .wrapping_mul(31)
            .wrapping_add(self.version.javaHashCode())
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for VersionHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}\t{}",
            self.getVersionedItem().unwrap_or("null"),
            self.getVersionString().unwrap_or("null")
        )
    }
}

impl Header for VersionHeader {
    fn toString(&self) -> Option<String> {
        Some(self.toString())
    }
    fn parse(&mut self, input: &str) -> Result<(), String> {
        self.parse(input)
    }
}
