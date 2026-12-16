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

//! Variant writer switches in Java declaration order.
#![allow(non_snake_case, non_camel_case_types)]
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Options {
    INDEX_ON_THE_FLY,
    DO_NOT_WRITE_GENOTYPES,
    ALLOW_MISSING_FIELDS_IN_HEADER,
    FORCE_BCF,
    USE_ASYNC_IO,
    WRITE_FULL_FORMAT_FIELD,
}
impl Options {
    pub const fn values() -> [Self; 6] {
        [
            Self::INDEX_ON_THE_FLY,
            Self::DO_NOT_WRITE_GENOTYPES,
            Self::ALLOW_MISSING_FIELDS_IN_HEADER,
            Self::FORCE_BCF,
            Self::USE_ASYNC_IO,
            Self::WRITE_FULL_FORMAT_FIELD,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::INDEX_ON_THE_FLY => "INDEX_ON_THE_FLY",
            Self::DO_NOT_WRITE_GENOTYPES => "DO_NOT_WRITE_GENOTYPES",
            Self::ALLOW_MISSING_FIELDS_IN_HEADER => "ALLOW_MISSING_FIELDS_IN_HEADER",
            Self::FORCE_BCF => "FORCE_BCF",
            Self::USE_ASYNC_IO => "USE_ASYNC_IO",
            Self::WRITE_FULL_FORMAT_FIELD => "WRITE_FULL_FORMAT_FIELD",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|v| v.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.variant.variantcontext.writer.Options.{name}")
            })
    }
}
impl fmt::Display for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
