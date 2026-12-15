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

//! The six HTSJDK genotype classifications in Java declaration order.
#![allow(non_snake_case, non_camel_case_types)]

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum GenotypeType {
    /// All alleles are no-calls.
    NO_CALL,
    HOM_REF,
    HET,
    HOM_VAR,
    /// There are no alleles in the genotype.
    UNAVAILABLE,
    /// Both called and uncalled alleles are present.
    MIXED,
}
impl GenotypeType {
    pub const fn values() -> [Self; 6] {
        [
            Self::NO_CALL,
            Self::HOM_REF,
            Self::HET,
            Self::HOM_VAR,
            Self::UNAVAILABLE,
            Self::MIXED,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::NO_CALL => "NO_CALL",
            Self::HOM_REF => "HOM_REF",
            Self::HET => "HET",
            Self::HOM_VAR => "HOM_VAR",
            Self::UNAVAILABLE => "UNAVAILABLE",
            Self::MIXED => "MIXED",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|t| t.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.variant.variantcontext.GenotypeType.{name}")
            })
    }
}
impl fmt::Display for GenotypeType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
