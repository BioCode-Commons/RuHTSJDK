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

//! Immutable display bytes and reference state for an HTSJDK allele.
#![allow(non_snake_case, deprecated)]

use super::AlleleError;
use crate::htsjdk::samtools::util::{decode_utf8, JavaComparable, StringUtil, TupleElement};
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

// Constants and single bases are allocation-free. Longer sequences are
// immutable shared buffers, so cloned genotype entries share their bytes.
#[derive(Debug, Clone)]
enum Bases {
    Constant(&'static [u8]),
    Shared(Arc<[u8]>),
}

#[derive(Debug, Clone)]
pub struct SimpleAllele {
    bases: Bases,
    reference: bool,
    symbolic: bool,
}

impl SimpleAllele {
    pub(super) const fn constant(bases: &'static [u8], reference: bool, symbolic: bool) -> Self {
        Self {
            bases: Bases::Constant(bases),
            reference,
            symbolic,
        }
    }
    /// Counterpart to the protected byte-array and string constructors.
    /// The public Allele.create factory also has a single-byte fast path.
    pub fn new(bases: impl AsRef<[u8]>, isRef: bool) -> Result<Self, AlleleError> {
        Self::fromMutableBases(&mut bases.as_ref().to_vec(), isRef)
    }
    /// Preserve the original constructor's in-place uppercase conversion.
    /// Subsequent edits to the supplied buffer cannot mutate the allele.
    pub fn fromMutableBases(bases: &mut [u8], isRef: bool) -> Result<Self, AlleleError> {
        if Self::wouldBeNullAllele(bases) {
            return Err(AlleleError::invalid("Null alleles are not supported"));
        }
        if Self::wouldBeNoCallAllele(bases) {
            if isRef {
                return Err(AlleleError::invalid(
                    "Cannot tag a NoCall allele as the reference allele",
                ));
            }
            return Ok(Self::NO_CALL);
        }
        let symbolic = Self::wouldBeSymbolicAllele(bases);
        if symbolic {
            if isRef {
                return Err(AlleleError::invalid(
                    "Cannot tag a symbolic allele as the reference allele",
                ));
            }
        } else {
            StringUtil::toUpperCaseInPlace(bases);
        }
        if !Self::acceptableAlleleBases(&*bases, isRef) {
            return Err(AlleleError::invalid(format!(
                "Unexpected base in allele bases '{}'",
                decode_utf8(bases.to_vec())
            )));
        }
        Ok(Self {
            bases: Bases::Shared(Arc::from(&*bases)),
            reference: isRef,
            symbolic,
        })
    }
    /// The protected copy constructor preserves symbolic and no-call state.
    pub fn fromAllele(allele: &Self, ignoreRefState: bool) -> Self {
        let mut copy = allele.clone();
        if ignoreRefState {
            copy.reference = false;
        }
        copy
    }

    /// HTSJDK first compares sequence lengths but then scans display bytes.
    /// Symbolic alleles can therefore raise a bounds error on a short prefix.
    pub fn isPrefixOf(&self, other: &Self) -> Result<bool, AlleleError> {
        if other.length() < self.length() {
            return Ok(false);
        }
        let rhs = other.getDisplayBases();
        for (i, base) in self.getDisplayBases().iter().enumerate() {
            let Some(next) = rhs.get(i) else {
                return Err(AlleleError::ArrayIndexOutOfBounds(format!(
                    "Index {i} out of bounds for length {}",
                    rhs.len()
                )));
            };
            if base != next {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub fn isNoCall(&self) -> bool {
        self.getDisplayBases().is_empty()
    }
    pub fn isCalled(&self) -> bool {
        !self.isNoCall()
    }
    pub fn isReference(&self) -> bool {
        self.reference
    }
    pub fn isNonReference(&self) -> bool {
        !self.reference
    }
    pub fn isSymbolic(&self) -> bool {
        self.symbolic
    }
    pub fn isBreakpoint(&self) -> bool {
        Self::wouldBeBreakpoint(self.getDisplayBases())
    }
    pub fn isSingleBreakend(&self) -> bool {
        Self::wouldBeSingleBreakend(self.getDisplayBases())
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
    pub fn getBases(&self) -> &[u8] {
        if self.symbolic {
            &[]
        } else {
            self.getDisplayBases()
        }
    }
    pub fn getBaseString(&self) -> String {
        if self.isNoCall() {
            Self::NO_CALL_STRING.into()
        } else {
            decode_utf8(self.getBases().to_vec())
        }
    }
    pub fn getDisplayString(&self) -> String {
        decode_utf8(self.getDisplayBases().to_vec())
    }
    pub fn getDisplayBases(&self) -> &[u8] {
        match &self.bases {
            Bases::Constant(b) => b,
            Bases::Shared(b) => b,
        }
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn equalsWithReferenceState(&self, other: &Self, ignoreRefState: bool) -> bool {
        (ignoreRefState || self.reference == other.reference)
            && self.getDisplayBases() == other.getDisplayBases()
    }
    pub fn hashCode(&self) -> i32 {
        let hash = self.getDisplayBases().iter().fold(1_i32, |h, &x| {
            h.wrapping_mul(31).wrapping_add(i32::from(x as i8))
        });
        hash.wrapping_mul(31)
            .wrapping_add(if self.reference { 1231 } else { 1237 })
    }
    pub fn basesMatch(&self, test: &[u8]) -> bool {
        self.getDisplayBases() == test
    }
    pub fn basesMatchString(&self, test: &str) -> bool {
        self.basesMatch(test.to_uppercase().as_bytes())
    }
    pub fn basesMatchAllele(&self, test: &Self) -> bool {
        self.basesMatch(test.getBases())
    }
    pub fn length(&self) -> i32 {
        self.getBases().len() as i32
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        self.cmp(other) as i32
    }
    pub fn isNonRefAllele(&self) -> bool {
        self == &Self::NON_REF_ALLELE || self == &Self::UNSPECIFIED_ALTERNATE_ALLELE
    }
}

impl PartialEq for SimpleAllele {
    fn eq(&self, other: &Self) -> bool {
        self.equalsWithReferenceState(other, false)
    }
}
impl Eq for SimpleAllele {}
impl Hash for SimpleAllele {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.reference.hash(state);
        self.getDisplayBases().hash(state);
    }
}
impl Ord for SimpleAllele {
    fn cmp(&self, other: &Self) -> Ordering {
        other.reference.cmp(&self.reference).then_with(|| {
            self.getDisplayBases()
                .iter()
                .map(|&b| b as i8)
                .cmp(other.getDisplayBases().iter().map(|&b| b as i8))
        })
    }
}
impl PartialOrd for SimpleAllele {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl fmt::Display for SimpleAllele {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.isNoCall() {
            return f.write_str(Self::NO_CALL_STRING);
        }
        match std::str::from_utf8(self.getDisplayBases()) {
            Ok(s) => f.write_str(s)?,
            Err(_) => f.write_str(&self.getDisplayString())?,
        }
        if self.reference {
            f.write_str("*")?;
        }
        Ok(())
    }
}
impl TupleElement for SimpleAllele {
    fn javaHashCode(&self) -> i32 {
        self.hashCode()
    }
    fn fmtJava(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl JavaComparable for SimpleAllele {
    fn javaCompareTo(&self, other: &Self) -> i32 {
        self.compareTo(other)
    }
}
