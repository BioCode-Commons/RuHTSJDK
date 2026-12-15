/*
 * The MIT License
 *
 * Copyright (c) 2016 Pierre Lindenbaum @yokofakun Institut du Thorax - Nantes - France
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

//! Structural variant types from VCF 4.2 in Java declaration order.
#![allow(non_snake_case)]

use super::{Allele, AlleleError};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum StructuralVariantType {
    DEL,
    INS,
    DUP,
    INV,
    CNV,
    BND,
}
impl StructuralVariantType {
    pub const fn values() -> [Self; 6] {
        [
            Self::DEL,
            Self::INS,
            Self::DUP,
            Self::INV,
            Self::CNV,
            Self::BND,
        ]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::DEL => "DEL",
            Self::INS => "INS",
            Self::DUP => "DUP",
            Self::INV => "INV",
            Self::CNV => "CNV",
            Self::BND => "BND",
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
                format!(
                    "No enum constant htsjdk.variant.variantcontext.StructuralVariantType.{name}"
                )
            })
    }
    /// A breakend needs adjacency information beyond the variant type.
    pub fn toSymbolicAltAllele(self) -> Result<Allele, AlleleError> {
        match self {
            Self::DEL => Ok(Allele::SV_SIMPLE_DEL),
            Self::INS => Ok(Allele::SV_SIMPLE_INS),
            Self::DUP => Ok(Allele::SV_SIMPLE_DUP),
            Self::INV => Ok(Allele::SV_SIMPLE_INV),
            Self::CNV => Ok(Allele::SV_SIMPLE_CNV),
            Self::BND => Err(AlleleError::UnsupportedOperation(
                "BND type does not have angle bracketed alt allele".into(),
            )),
        }
    }
}
impl fmt::Display for StructuralVariantType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
