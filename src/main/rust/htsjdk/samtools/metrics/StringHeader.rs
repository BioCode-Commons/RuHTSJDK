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

//! A single descriptive string in a metrics-file header.
#![allow(non_snake_case)]
use super::Header;
use crate::htsjdk::samtools::util::java_trim;
use crate::htsjdk::samtools::util::{StringUtil, TupleElement};

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct StringHeader {
    value: Option<String>,
}

impl StringHeader {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn withValue(value: &str) -> Result<Self, String> {
        let mut header = Self::new();
        header.setValue(value)?;
        Ok(header)
    }
    /// String.trim removes UTF-16 values through U+0020. Unlike setValue,
    /// parsing accepts internal newlines and leaves them intact.
    pub fn parse(&mut self, input: &str) -> Result<(), String> {
        self.value = Some(java_trim(input).to_owned());
        Ok(())
    }
    pub fn getValue(&self) -> Option<&str> {
        self.value.as_deref()
    }
    pub fn setValue(&mut self, value: &str) -> Result<(), String> {
        self.value = Some(StringUtil::assertCharactersNotInString(value, &['\n'])?.to_owned());
        Ok(())
    }
    pub fn toString(&self) -> Option<String> {
        self.value.clone()
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        self.value.javaHashCode()
    }
}

impl Header for StringHeader {
    fn toString(&self) -> Option<String> {
        self.toString()
    }
    fn parse(&mut self, input: &str) -> Result<(), String> {
        self.parse(input)
    }
}
