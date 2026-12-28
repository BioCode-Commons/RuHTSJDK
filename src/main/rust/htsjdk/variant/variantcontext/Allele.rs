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

//! Canonical allele values and factories. The Java Allele interface has
//! one built-in implementation. The Rust alias keeps a concrete, immutable
//! value in genotype vectors and exposes the same factories on both names.
#![allow(non_snake_case, deprecated)]

use super::SimpleAllele;
use std::fmt;

pub type Allele = SimpleAllele;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlleleError {
    IllegalArgument(String),
    UnsupportedOperation(String),
    ArrayIndexOutOfBounds(String),
}
impl AlleleError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::UnsupportedOperation(_) => "java.lang.UnsupportedOperationException",
            Self::ArrayIndexOutOfBounds(_) => "java.lang.ArrayIndexOutOfBoundsException",
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::IllegalArgument(s)
            | Self::UnsupportedOperation(s)
            | Self::ArrayIndexOutOfBounds(s) => s,
        }
    }
    pub(super) fn invalid(message: impl Into<String>) -> Self {
        Self::IllegalArgument(message.into())
    }
}
impl fmt::Display for AlleleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for AlleleError {}

// The static is distinct for each expansion, including REF_A and ALT_A.
macro_rules! singleton {
    ($byte:literal,$reference:expr) => {{
        static CELL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new($byte);
        Self::single(&CELL, $reference)
    }};
    ($bytes:expr, $reference:expr, $symbolic:expr) => {{
        static SLOT: std::sync::OnceLock<crate::htsjdk::samtools::SAMRecordBuffer> =
            std::sync::OnceLock::new();
        Self::constant($bytes, $reference, $symbolic, &SLOT)
    }};
}

impl SimpleAllele {
    pub const NO_CALL_STRING: &'static str = ".";
    pub const SPAN_DEL_STRING: &'static str = "*";
    pub const SINGLE_BREAKEND_INDICATOR: char = '.';
    pub const BREAKEND_EXTENDING_RIGHT: char = '[';
    pub const BREAKEND_EXTENDING_LEFT: char = ']';
    pub const SYMBOLIC_ALLELE_START: char = '<';
    pub const SYMBOLIC_ALLELE_END: char = '>';
    pub const NON_REF_STRING: &'static str = "<NON_REF>";
    pub const UNSPECIFIED_ALTERNATE_ALLELE_STRING: &'static str = "<*>";

    pub const REF_A: Self = singleton!(b'A', true);
    pub const ALT_A: Self = singleton!(b'A', false);
    pub const REF_C: Self = singleton!(b'C', true);
    pub const ALT_C: Self = singleton!(b'C', false);
    pub const REF_G: Self = singleton!(b'G', true);
    pub const ALT_G: Self = singleton!(b'G', false);
    pub const REF_T: Self = singleton!(b'T', true);
    pub const ALT_T: Self = singleton!(b'T', false);
    pub const REF_N: Self = singleton!(b'N', true);
    pub const ALT_N: Self = singleton!(b'N', false);
    pub const SPAN_DEL: Self = singleton!(b'*', false);
    pub const NO_CALL: Self = singleton!(b"", false, false);
    pub const NON_REF_ALLELE: Self = singleton!(b"<NON_REF>", false, true);
    pub const UNSPECIFIED_ALTERNATE_ALLELE: Self = singleton!(b"<*>", false, true);
    pub const SV_SIMPLE_DEL: Self = singleton!(b"<DEL>", false, true);
    pub const SV_SIMPLE_INS: Self = singleton!(b"<INS>", false, true);
    pub const SV_SIMPLE_INV: Self = singleton!(b"<INV>", false, true);
    pub const SV_SIMPLE_CNV: Self = singleton!(b"<CNV>", false, true);
    pub const SV_SIMPLE_DUP: Self = singleton!(b"<DUP>", false, true);

    /// String and byte-array overloads. Single bases use shared static storage.
    pub fn create(bases: impl AsRef<[u8]>, isRef: bool) -> Result<Self, AlleleError> {
        let bases = bases.as_ref();
        if let [base] = bases {
            Self::createByte(*base, isRef)
        } else {
            Self::new(bases, isRef)
        }
    }
    pub fn createAlternate(bases: impl AsRef<[u8]>) -> Result<Self, AlleleError> {
        Self::create(bases, false)
    }
    pub fn createOptional(bases: Option<&[u8]>, isRef: bool) -> Result<Self, AlleleError> {
        let bases=bases.ok_or_else(||AlleleError::invalid(
            "create: the Allele base string cannot be null; use new Allele() or new Allele(\"\") to create a Null allele"
        ))?;
        Self::create(bases, isRef)
    }
    pub fn createByte(base: u8, isRef: bool) -> Result<Self, AlleleError> {
        Ok(match base {
            b'.' if isRef => {
                return Err(AlleleError::invalid(
                    "Cannot tag a NoCall allele as the reference allele",
                ))
            }
            b'*' if isRef => {
                return Err(AlleleError::invalid(
                    "Cannot tag a spanning deletions allele as the reference allele",
                ))
            }
            b'.' => Self::NO_CALL,
            b'*' => Self::SPAN_DEL,
            b'A' | b'a' => {
                if isRef {
                    Self::REF_A
                } else {
                    Self::ALT_A
                }
            }
            b'C' | b'c' => {
                if isRef {
                    Self::REF_C
                } else {
                    Self::ALT_C
                }
            }
            b'G' | b'g' => {
                if isRef {
                    Self::REF_G
                } else {
                    Self::ALT_G
                }
            }
            b'T' | b't' => {
                if isRef {
                    Self::REF_T
                } else {
                    Self::ALT_T
                }
            }
            b'N' | b'n' => {
                if isRef {
                    Self::REF_N
                } else {
                    Self::ALT_N
                }
            }
            _ => {
                // A Java byte is sign-extended before conversion to char.
                let ch = char::from_u32(u32::from(base as i8 as u16))
                    .unwrap_or(char::REPLACEMENT_CHARACTER);
                return Err(AlleleError::invalid(format!(
                    "Illegal base [{ch}] seen in the allele"
                )));
            }
        })
    }
    pub fn createAlternateByte(base: u8) -> Result<Self, AlleleError> {
        Self::createByte(base, false)
    }

    /// Allele.create(Allele, boolean) revalidates getBases(). For a symbolic
    /// or no-call input that array is empty and the null-allele check fails.
    pub fn createFromAllele(allele: &Self, ignoreRefState: bool) -> Result<Self, AlleleError> {
        allele.revalidated_copy(allele.isReference() && !ignoreRefState)
    }
    pub fn extend(left: &Self, right: &[u8]) -> Result<Self, AlleleError> {
        if left.isSymbolic() {
            return Err(AlleleError::invalid("Cannot extend a symbolic allele"));
        }
        let mut bases = left.getBases().to_vec();
        bases.extend_from_slice(right);
        Self::create(bases, left.isReference())
    }

    #[deprecated(note = "Retained for compatibility with HTSJDK")]
    pub fn wouldBeNullAllele(bases: &[u8]) -> bool {
        bases.is_empty() || bases == b"-"
    }
    #[deprecated(note = "Retained for compatibility with HTSJDK")]
    pub fn wouldBeStarAllele(bases: &[u8]) -> bool {
        bases == b"*"
    }
    #[deprecated(note = "Retained for compatibility with HTSJDK")]
    pub fn wouldBeNoCallAllele(bases: &[u8]) -> bool {
        bases == b"."
    }
    #[deprecated(note = "Retained for compatibility with HTSJDK")]
    pub fn wouldBeSymbolicAllele(bases: &[u8]) -> bool {
        bases.len() > 1
            && (bases[0] == b'<'
                || bases[bases.len() - 1] == b'>'
                || Self::wouldBeBreakpoint(bases)
                || Self::wouldBeSingleBreakend(bases))
    }
    #[deprecated(note = "Retained for compatibility with HTSJDK")]
    pub fn wouldBeBreakpoint(bases: &[u8]) -> bool {
        bases.len() > 1 && bases.iter().any(|&b| matches!(b, b'[' | b']'))
    }
    #[deprecated(note = "Retained for compatibility with HTSJDK")]
    pub fn wouldBeSingleBreakend(bases: &[u8]) -> bool {
        bases.len() > 1 && (bases[0] == b'.' || bases[bases.len() - 1] == b'.')
    }

    /// Syntax validation is less restrictive than construction. It accepts
    /// a symbolic or no-call spelling even in reference mode.
    pub fn acceptableAlleleBases(bases: impl AsRef<[u8]>, isReferenceAllele: bool) -> bool {
        let b = bases.as_ref();
        if Self::wouldBeNullAllele(b) {
            return false;
        }
        if Self::wouldBeNoCallAllele(b) || Self::wouldBeSymbolicAllele(b) {
            return true;
        }
        if Self::wouldBeStarAllele(b) {
            return !isReferenceAllele;
        }
        b.iter()
            .all(|c| matches!(c.to_ascii_uppercase(), b'A' | b'C' | b'G' | b'T' | b'N'))
    }
    /// The one-argument Java overload assumes a reference allele.
    pub fn acceptableReferenceBases(bases: impl AsRef<[u8]>) -> bool {
        Self::acceptableAlleleBases(bases, true)
    }
    pub fn oneIsPrefixOfOther(a: &Self, b: &Self) -> Result<bool, AlleleError> {
        if b.length() >= a.length() {
            a.isPrefixOf(b)
        } else {
            b.isPrefixOf(a)
        }
    }
}
