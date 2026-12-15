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

//! Primitive field types accepted in VCF header declarations.
#![allow(non_snake_case)]
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VCFHeaderLineType {
    Integer,
    Float,
    String,
    Character,
    Flag,
}
impl VCFHeaderLineType {
    pub const fn values() -> [Self; 5] {
        [
            Self::Integer,
            Self::Float,
            Self::String,
            Self::Character,
            Self::Flag,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Integer => "Integer",
            Self::Float => "Float",
            Self::String => "String",
            Self::Character => "Character",
            Self::Flag => "Flag",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|t| t.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.variant.vcf.VCFHeaderLineType.{name}"))
    }
}
impl fmt::Display for VCFHeaderLineType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
