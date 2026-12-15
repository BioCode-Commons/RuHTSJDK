/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Encodings and aliases used by strand-aware features.
#![allow(non_snake_case)]
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Strand {
    POSITIVE,
    NEGATIVE,
    NONE,
}
impl Strand {
    pub const FORWARD: Self = Self::POSITIVE;
    pub const REVERSE: Self = Self::NEGATIVE;
    pub const fn values() -> [Self; 3] {
        [Self::POSITIVE, Self::NEGATIVE, Self::NONE]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::POSITIVE => "POSITIVE",
            Self::NEGATIVE => "NEGATIVE",
            Self::NONE => "NONE",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|s| s.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.tribble.annotation.Strand.{name}"))
    }
    /// Java decode(char).
    pub const fn decodeChar(ch: char) -> Self {
        match ch {
            '+' => Self::POSITIVE,
            '-' => Self::NEGATIVE,
            _ => Self::NONE,
        }
    }
    /// Java decode(String), with None corresponding to a null encoding.
    pub fn decode<'a>(encoding: impl Into<Option<&'a str>>) -> Self {
        match encoding.into() {
            Some("+") => Self::POSITIVE,
            Some("-") => Self::NEGATIVE,
            _ => Self::NONE,
        }
    }
    #[deprecated(note = "Use decode")]
    pub fn toStrand<'a>(encoding: impl Into<Option<&'a str>>) -> Self {
        Self::decode(encoding)
    }
    pub const fn encode(self) -> &'static str {
        match self {
            Self::POSITIVE => "+",
            Self::NEGATIVE => "-",
            Self::NONE => ".",
        }
    }
    pub const fn encodeAsChar(self) -> char {
        self.encode().as_bytes()[0] as char
    }
    pub fn toString(self) -> String {
        self.encode().to_owned()
    }
}
impl fmt::Display for Strand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.encode())
    }
}
