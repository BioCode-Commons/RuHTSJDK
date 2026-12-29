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

//! Display bytes and reference state for an HTSJDK allele.
#![allow(non_snake_case, deprecated)]

use super::AlleleError;
use crate::htsjdk::samtools::util::{decode_utf8, JavaComparable, StringUtil, TupleElement};
use crate::htsjdk::samtools::{SAMRecordBuffer, SAMRecordBufferMut};
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    ops::{Deref, DerefMut},
    sync::{
        atomic::{AtomicU8, Ordering as AtomicOrdering},
        Arc, OnceLock,
    },
};

// Each Java singleton owns a distinct array. Read-only users need no
// allocation. Initialize its shared handle only on the first editable access.
#[derive(Debug, Clone)]
enum Bases {
    Single(&'static AtomicU8),
    Constant(&'static [u8], &'static OnceLock<SAMRecordBuffer>),
    Shared(SAMRecordBuffer),
    // Allele.create(Allele, ...) and the protected array constructor
    // create a new allele object while retaining another object's bases.
    Rewrapped(Arc<Bases>),
}

impl Bases {
    fn storage(&self) -> &Self {
        match self {
            Self::Rewrapped(inner) => inner,
            _ => self,
        }
    }

    fn rewrapped(&self) -> Self {
        Self::Rewrapped(Arc::new(self.storage().clone()))
    }

    #[inline]
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Single(cell) => {
                // A borrowed slice remains valid after any later byte edit.
                static VALUES: [[u8; 1]; 256] = {
                    let mut table = [[0]; 256];
                    let mut n = 0;
                    while n < 256 {
                        table[n] = [n as u8];
                        n += 1;
                    }
                    table
                };
                &VALUES[usize::from(cell.load(AtomicOrdering::Relaxed))]
            }
            Self::Constant(bytes, slot) => slot.get().map_or(*bytes, SAMRecordBuffer::as_slice),
            Self::Shared(handle) => handle.as_slice(),
            Self::Rewrapped(inner) => inner.bytes(),
        }
    }

    fn handle(&self) -> AlleleBuffer {
        match self.storage() {
            Self::Constant(bytes, slot) => slot
                .get_or_init(|| SAMRecordBuffer::new(bytes.to_vec()))
                .clone()
                .into(),
            other => AlleleBuffer(other.clone()),
        }
    }
}

/// A live, fixed-length Java allele array. Clones share all published edits.
#[derive(Clone, Debug)]
pub struct AlleleBuffer(Bases);

impl From<SAMRecordBuffer> for AlleleBuffer {
    fn from(buffer: SAMRecordBuffer) -> Self {
        Self(Bases::Shared(buffer))
    }
}

impl AlleleBuffer {
    pub fn as_slice(&self) -> &[u8] {
        self.0.bytes()
    }

    /// The guard publishes its final contents when dropped.
    pub fn edit(&mut self) -> AlleleBufferMut<'_> {
        AlleleBufferMut(match &mut self.0 {
            Bases::Shared(buffer) => Edit::Array(buffer.edit()),
            Bases::Single(cell) => Edit::Single(cell, [cell.load(AtomicOrdering::Relaxed)]),
            Bases::Constant(..) | Bases::Rewrapped(_) => {
                unreachable!("editable handles only contain mutable storage")
            }
        })
    }
}

enum Edit<'a> {
    Array(SAMRecordBufferMut<'a>),
    Single(&'static AtomicU8, [u8; 1]),
}

/// Mutable view of a shared allele array.
pub struct AlleleBufferMut<'a>(Edit<'a>);
impl Deref for AlleleBufferMut<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match &self.0 {
            Edit::Array(b) => b,
            Edit::Single(_, b) => b,
        }
    }
}
impl DerefMut for AlleleBufferMut<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        match &mut self.0 {
            Edit::Array(b) => b,
            Edit::Single(_, b) => b,
        }
    }
}
impl Drop for AlleleBufferMut<'_> {
    fn drop(&mut self) {
        if let Edit::Single(cell, b) = &self.0 {
            cell.store(b[0], AtomicOrdering::Relaxed);
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimpleAllele {
    bases: Bases,
    reference: bool,
    symbolic: bool,
}

impl SimpleAllele {
    pub(super) const fn single(cell: &'static AtomicU8, reference: bool) -> Self {
        Self {
            bases: Bases::Single(cell),
            reference,
            symbolic: false,
        }
    }

    /// Only for consumers that explicitly use Java object identity.
    /// Clones share an object. Equal content alone is insufficient.
    pub(super) fn same_instance(&self, other: &Self) -> bool {
        match (&self.bases, &other.bases) {
            (Bases::Single(a), Bases::Single(b)) => std::ptr::eq(*a, *b),
            (Bases::Constant(_, a), Bases::Constant(_, b)) => std::ptr::eq(*a, *b),
            // These constructors own distinct, nonempty byte allocations.
            // Aliasing constructors use Rewrapped instead.
            (Bases::Shared(a), Bases::Shared(b)) => std::ptr::eq(a.as_slice(), b.as_slice()),
            (Bases::Rewrapped(a), Bases::Rewrapped(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn new_no_call() -> Self {
        Self {
            bases: Self::NO_CALL.bases.rewrapped(),
            ..Self::NO_CALL
        }
    }

    pub(super) fn key(&self) -> (bool, &[u8]) {
        (self.reference, self.getDisplayBases())
    }

    pub(super) const fn constant(
        bases: &'static [u8],
        reference: bool,
        symbolic: bool,
        slot: &'static OnceLock<SAMRecordBuffer>,
    ) -> Self {
        Self {
            bases: Bases::Constant(bases, slot),
            reference,
            symbolic,
        }
    }
    /// Counterpart to the protected byte-array and string constructors.
    /// The public Allele.create factory also has a single-byte fast path.
    pub fn new(bases: impl AsRef<[u8]>, isRef: bool) -> Result<Self, AlleleError> {
        let mut bytes = bases.as_ref().to_vec();
        let Some(symbolic) = Self::prepare(&mut bytes, isRef)? else {
            return Ok(Self::new_no_call());
        };
        Ok(Self {
            bases: Bases::Shared(bytes.into()),
            reference: isRef,
            symbolic,
        })
    }

    /// Uppercase the borrowed input in place. Use fromSharedBases to keep a
    /// live handle to the original array after the constructor returns.
    pub fn fromMutableBases(bases: &mut [u8], isRef: bool) -> Result<Self, AlleleError> {
        let Some(symbolic) = Self::prepare(bases, isRef)? else {
            return Ok(Self::new_no_call());
        };
        Ok(Self {
            bases: Bases::Shared(bases.to_vec().into()),
            reference: isRef,
            symbolic,
        })
    }

    /// The protected Java byte-array constructor keeps the caller's storage.
    /// The public create factory still copies its byte-array argument.
    pub fn fromSharedBases(
        bases: impl Into<AlleleBuffer>,
        isRef: bool,
    ) -> Result<Self, AlleleError> {
        Self::from_storage(bases.into().0, isRef)
    }

    // Allele.create(Allele, boolean) passes getBases() to the constructor.
    // Revalidate even if the source was valid before a caller edited it.
    pub(super) fn revalidated_copy(&self, isRef: bool) -> Result<Self, AlleleError> {
        if self.symbolic {
            return Err(AlleleError::invalid("Null alleles are not supported"));
        }
        Self::from_storage(self.bases.clone(), isRef)
    }

    fn from_storage(bases: Bases, isRef: bool) -> Result<Self, AlleleError> {
        let Some(symbolic) = Self::classify(bases.bytes(), isRef)? else {
            return Ok(Self::new_no_call());
        };
        if !symbolic && bases.bytes().iter().any(u8::is_ascii_lowercase) {
            StringUtil::toUpperCaseInPlace(&mut bases.handle().edit());
        }
        Self::validate(bases.bytes(), isRef)?;
        Ok(Self {
            bases: bases.rewrapped(),
            reference: isRef,
            symbolic,
        })
    }

    fn prepare(bases: &mut [u8], isRef: bool) -> Result<Option<bool>, AlleleError> {
        let Some(symbolic) = Self::classify(bases, isRef)? else {
            return Ok(None);
        };
        if !symbolic {
            StringUtil::toUpperCaseInPlace(bases);
        }
        Self::validate(bases, isRef)?;
        Ok(Some(symbolic))
    }

    fn classify(bases: &[u8], isRef: bool) -> Result<Option<bool>, AlleleError> {
        if Self::wouldBeNullAllele(bases) {
            return Err(AlleleError::invalid("Null alleles are not supported"));
        }
        if Self::wouldBeNoCallAllele(bases) {
            if isRef {
                return Err(AlleleError::invalid(
                    "Cannot tag a NoCall allele as the reference allele",
                ));
            }
            return Ok(None);
        }
        let symbolic = Self::wouldBeSymbolicAllele(bases);
        if symbolic && isRef {
            return Err(AlleleError::invalid(
                "Cannot tag a symbolic allele as the reference allele",
            ));
        }
        Ok(Some(symbolic))
    }

    fn validate(bases: &[u8], isRef: bool) -> Result<(), AlleleError> {
        if !Self::acceptableAlleleBases(bases, isRef) {
            return Err(AlleleError::invalid(format!(
                "Unexpected base in allele bases '{}'",
                decode_utf8(bases.to_vec())
            )));
        }
        Ok(())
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
    #[inline]
    pub fn isNoCall(&self) -> bool {
        // Array edits cannot change the length or the no-call flag.
        matches!(self.bases.storage(), Bases::Constant(bytes, _) if bytes.is_empty())
    }
    #[inline]
    pub fn isCalled(&self) -> bool {
        !self.isNoCall()
    }
    #[inline]
    pub fn isReference(&self) -> bool {
        self.reference
    }
    #[inline]
    pub fn isNonReference(&self) -> bool {
        !self.reference
    }
    #[inline]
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
        if self.isNoCall() {
            return Self::NO_CALL_STRING.into();
        }
        let bytes = self.getDisplayBases();
        let mut rendered = Vec::with_capacity(bytes.len() + usize::from(self.reference));
        rendered.extend_from_slice(bytes);
        if self.reference {
            rendered.push(b'*');
        }
        decode_utf8(rendered)
    }
    #[inline]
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
    /// A borrowed view remains a snapshot if a handle publishes a later edit.
    #[inline]
    pub fn getDisplayBases(&self) -> &[u8] {
        self.bases.bytes()
    }

    /// Fixed-length array corresponding to Java getBases(). Symbolic alleles
    /// expose an empty array here. Drop the edit guard to publish changes.
    pub fn getBasesBuffer(&self) -> AlleleBuffer {
        if self.symbolic {
            Self::NO_CALL.getDisplayBasesBuffer()
        } else {
            self.getDisplayBasesBuffer()
        }
    }

    /// Live array corresponding to Java getDisplayBases(), including symbols.
    /// Edits affect aliases and can change equality and hashing. Never edit a
    /// key in a collection. Single-base factory values are shared globally.
    pub fn getDisplayBasesBuffer(&self) -> AlleleBuffer {
        self.bases.handle()
    }

    /// Compare the allele and its reference state.
    #[inline]
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    #[inline]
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
    #[inline]
    pub fn basesMatch(&self, test: &[u8]) -> bool {
        self.getDisplayBases() == test
    }
    pub fn basesMatchString(&self, test: &str) -> bool {
        if test.is_ascii() {
            let bases = self.getDisplayBases();
            return bases.len() == test.len()
                && bases
                    .iter()
                    .zip(test.bytes())
                    .all(|(&base, b)| base == b.to_ascii_uppercase());
        }
        self.basesMatch(test.to_uppercase().as_bytes())
    }
    #[inline]
    pub fn basesMatchAllele(&self, test: &Self) -> bool {
        self.basesMatch(test.getBases())
    }
    #[inline]
    pub fn length(&self) -> i32 {
        if self.symbolic {
            return 0;
        }
        match &self.bases {
            Bases::Single(_) => 1,
            Bases::Constant(bytes, _) => bytes.len() as i32,
            Bases::Shared(b) => b.as_slice().len() as i32,
            Bases::Rewrapped(inner) => inner.bytes().len() as i32,
        }
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        self.cmp(other) as i32
    }
    pub fn isNonRefAllele(&self) -> bool {
        if self.reference {
            return false;
        }
        let bases = self.getDisplayBases();
        bases == Self::NON_REF_ALLELE.getDisplayBases()
            || bases == Self::UNSPECIFIED_ALTERNATE_ALLELE.getDisplayBases()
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
