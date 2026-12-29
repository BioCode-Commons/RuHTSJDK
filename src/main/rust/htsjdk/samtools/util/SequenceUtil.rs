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

//! Sequence and SAM alignment utilities. Byte slices retain the bit patterns
//! of Java byte arrays. Slice coordinates and CIGAR lengths are signed, with
//! zero-based reference offsets and one-based record positions.
//!
//! The shorter method names use the Java default arguments. Additional
//! overloads specify a range, reference offset, strand, or comparison policy.
#![allow(non_snake_case, non_upper_case_globals)]

use super::super::{
    fastq::FastqConstants, Cigar, CigarElement, CigarOperator as Op, SAMAttributeError,
    SAMException, SAMRecord, SAMRecordError, SAMSequenceDictionary as Dictionary,
    SAMSequenceRecord as Sequence, SAMTag, SAMTagValue,
};
use super::{StringUtil, Tuple};
use md5::{Digest, Md5};
use std::{
    error::Error,
    fmt::{self, Write as _},
    path::Path,
};

#[derive(Debug, Default)]
pub struct SequenceListsDifferException(SAMException);
impl SequenceListsDifferException {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn withMessage(message: impl Into<String>) -> Self {
        Self(SAMException::withMessage(message))
    }
    pub fn withCause(cause: impl Error + Send + Sync + 'static) -> Self {
        Self(SAMException::withCause(cause))
    }
    pub fn withMessageAndCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self(SAMException::withMessageAndCause(message, cause))
    }
    pub fn getClassName(&self) -> &'static str {
        "htsjdk.samtools.util.SequenceUtil$SequenceListsDifferException"
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.0.getMessage()
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.0.getCause()
    }
    pub fn toString(&self) -> String {
        match self.getMessage() {
            Some(message) => format!("{}: {message}", self.getClassName()),
            None => self.getClassName().to_owned(),
        }
    }
}
impl fmt::Display for SequenceListsDifferException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or("SequenceListsDifferException"))
    }
}
impl Error for SequenceListsDifferException {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.getCause()
    }
}

#[derive(Debug)]
pub enum SequenceUtilError {
    Record(SAMRecordError),
    Sam(SAMException),
    Dictionaries(SequenceListsDifferException),
    NumberFormat(String),
    NegativeArraySize(i32),
    Capacity,
}
type Failure = SequenceUtilError;
type Result<T> = std::result::Result<T, Failure>;
impl SequenceUtilError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Record(e) => e.className(),
            Self::Sam(e) => e.getClassName(),
            Self::Dictionaries(e) => e.getClassName(),
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
            Self::NegativeArraySize(_) => "java.lang.NegativeArraySizeException",
            Self::Capacity => "java.lang.OutOfMemoryError",
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
    pub fn getMessageOrNull(&self) -> Option<String> {
        match self {
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            _ => Some(self.to_string()),
        }
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Sam(e) => e.getCause(),
            Self::Dictionaries(e) => e.getCause(),
            _ => None,
        }
    }
    fn sam(message: impl Into<String>) -> Self {
        Self::Sam(SAMException::withMessage(message))
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::Record(SAMRecordError::IllegalArgument(message.into()))
    }
    fn bounds(index: i32, length: usize) -> Self {
        Self::Record(SAMRecordError::Index(format!(
            "Index {index} out of bounds for length {length}"
        )))
    }
    fn different(message: impl Into<String>) -> Self {
        Self::Dictionaries(SequenceListsDifferException::withMessage(message))
    }
}
impl fmt::Display for SequenceUtilError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::Sam(e) => fmt::Display::fmt(e, f),
            Self::Dictionaries(e) => fmt::Display::fmt(e, f),
            Self::NumberFormat(s) => f.write_str(s),
            Self::NegativeArraySize(n) => fmt::Display::fmt(n, f),
            Self::Capacity => f.write_str("Requested array size exceeds VM limit"),
        }
    }
}
impl Error for SequenceUtilError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.getCause()
    }
}
impl From<SAMRecordError> for SequenceUtilError {
    fn from(error: SAMRecordError) -> Self {
        Self::Record(error)
    }
}
impl From<SAMAttributeError> for SequenceUtilError {
    fn from(error: SAMAttributeError) -> Self {
        Self::Record(error.into())
    }
}

const BAM_BASES: &[u8] = b"=ABCDGHKMNRSTVWY";
const BAM_LOOKUP: [u8; 127] = {
    let mut lookup = [b'N'; 127];
    let mut i = 0;
    while i < BAM_BASES.len() {
        let value = BAM_BASES[i];
        lookup[value as usize] = value;
        // HTSJDK adds the same offset for '=' as for letters.
        lookup[(value + 32) as usize] = value;
        i += 1;
    }
    lookup
};

// Equivalence: EQH-BASE-MASKS
/// The bases that an IUPAC code stands for, one bit each.
const fn iupac_mask(base: u8) -> u8 {
    match base.to_ascii_uppercase() {
        b'A' => 1,
        b'C' => 2,
        b'G' => 4,
        b'T' => 8,
        b'M' => 3,
        b'R' => 5,
        b'W' => 9,
        b'S' => 6,
        b'Y' => 10,
        b'K' => 12,
        b'V' => 7,
        b'H' => 11,
        b'D' => 13,
        b'B' => 14,
        b'N' | b'.' => 15,
        _ => 0,
    }
}
// Equivalence: EQH-BASE-MASKS
/// `MASKS[b] == iupac_mask(b)` for every byte `b`.
static MASKS: [u8; 256] = {
    let mut masks = [0; 256];
    let mut base = 0;
    while base < masks.len() {
        masks[base] = iupac_mask(base as u8);
        base += 1;
    }
    masks
};
#[inline]
const fn mask(base: u8) -> u8 {
    MASKS[base as usize]
}
fn checked_mask(base: u8) -> Result<u8> {
    if base >= 127 {
        return Err(Failure::bounds(i32::from(base as i8), 127));
    }
    Ok(mask(base))
}
fn byte(data: &[u8], index: i32) -> Result<u8> {
    data.get(index as usize)
        .copied()
        .ok_or_else(|| Failure::bounds(index, data.len()))
}
fn describe(sequence: &Sequence) -> String {
    let mut out = format!(
        "{}/{}/{}",
        sequence.getSequenceIndex(),
        sequence.getSequenceLength(),
        sequence.getSequenceName().unwrap_or("null")
    );
    for (key, value) in sequence.getAttributes() {
        let _ = write!(out, "/{key}={value}");
    }
    out
}
fn absolute(path: &Path) -> String {
    let full = super::IOUtil::absolutePath(path).unwrap_or_else(|_| path.to_owned());
    full.display().to_string()
}

pub struct SequenceUtil;
impl SequenceUtil {
    pub const a: u8 = b'a';
    pub const c: u8 = b'c';
    pub const g: u8 = b'g';
    pub const t: u8 = b't';
    pub const n: u8 = b'n';
    pub const A: u8 = b'A';
    pub const C: u8 = b'C';
    pub const G: u8 = b'G';
    pub const T: u8 = b'T';
    pub const N: u8 = b'N';
    pub const VALID_BASES_UPPER: [u8; 4] = *b"ACGT";
    pub const VALID_BASES_LOWER: [u8; 4] = *b"acgt";

    pub fn getBamReadBaseLookup() -> [u8; 127] {
        BAM_LOOKUP
    }
    pub fn reverseComplement(sequence: &str) -> String {
        let mut bytes = StringUtil::stringToBytes(sequence);
        Self::reverseComplementInPlace(&mut bytes);
        StringUtil::bytesToString(&bytes)
    }
    #[inline]
    pub const fn basesEqual(left: u8, right: u8) -> bool {
        left < 127 && right < 127 && mask(left) == mask(right)
    }
    #[inline]
    pub const fn readBaseMatchesRefBaseWithAmbiguity(read: u8, reference: u8) -> bool {
        read < 127 && reference < 127 && (mask(read) & mask(reference)) == mask(read)
    }
    #[inline]
    pub const fn isNoCall(base: u8) -> bool {
        matches!(base, b'N' | b'n' | b'.')
    }
    #[inline]
    pub const fn isValidBase(base: u8) -> bool {
        matches!(base.to_ascii_uppercase(), b'A' | b'C' | b'G' | b'T')
    }
    #[inline]
    pub const fn isUpperACGTN(base: u8) -> bool {
        matches!(base, b'A' | b'C' | b'G' | b'T' | b'N')
    }
    pub const fn getIUPACCodesString() -> &'static str {
        ".aAbBcCdDgGhHkKmMnNrRsStTvVwWyY"
    }
    #[inline]
    pub const fn isIUPAC(base: u8) -> bool {
        mask(base) != 0
    }
    pub fn calculateGc(bases: &[u8]) -> f64 {
        let gc = bases
            .iter()
            .filter(|&&b| matches!(b, b'C' | b'G' | b'c' | b'g'))
            .count();
        gc as f64 / bases.len() as f64
    }
    pub fn isBamReadBase(base: u8) -> bool {
        BAM_BASES.contains(&base)
    }
    pub fn toBamReadBasesInPlace(bases: &mut [u8]) -> Result<&mut [u8]> {
        for b in bases.iter_mut() {
            *b = *BAM_LOOKUP
                .get(*b as usize)
                .ok_or_else(|| Failure::bounds(i32::from(*b as i8), 127))?;
        }
        Ok(bases)
    }

    pub fn assertSequenceListsEqual<'a>(
        first: impl Into<Option<&'a [Sequence]>>,
        second: impl Into<Option<&'a [Sequence]>>,
    ) -> Result<()> {
        Self::assertSequenceListsEqualWithPrefix(first, second, false)
    }
    pub fn assertSequenceListsEqualWithPrefix<'a>(
        first: impl Into<Option<&'a [Sequence]>>,
        second: impl Into<Option<&'a [Sequence]>>,
        prefix: bool,
    ) -> Result<()> {
        let (Some(first), Some(second)) = (first.into(), second.into()) else {
            return Ok(());
        };
        if prefix {
            if first.is_empty() || second.is_empty() {
                return Err(Failure::different(
                    "Neither of the dictionaries can be empty.",
                ));
            }
        } else if first.len() != second.len() {
            return Err(Failure::different(format!(
                "Sequence dictionaries are not the same size ({}, {})",
                first.len(),
                second.len()
            )));
        }
        for (i, (a, b)) in first.iter().zip(second).enumerate() {
            if !a.isSameSequence(Some(b)).map_err(Failure::NumberFormat)? {
                return Err(Failure::different(format!(
                    "Sequences at index {i} don't match: {} {}",
                    describe(a),
                    describe(b)
                )));
            }
        }
        Ok(())
    }

    pub fn areSequenceDictionariesEqual<'a>(
        first: impl Into<Option<&'a Dictionary>>,
        second: impl Into<Option<&'a Dictionary>>,
    ) -> Result<bool> {
        match (first.into(), second.into()) {
            (None, None) => Ok(true),
            (Some(a), Some(b)) => match Self::assertSequenceDictionariesEqual(a, b) {
                Ok(()) => Ok(true),
                Err(Failure::Dictionaries(_)) => Ok(false),
                Err(e) => Err(e),
            },
            _ => Ok(false),
        }
    }
    pub fn assertSequenceDictionariesEqual<'a>(
        first: impl Into<Option<&'a Dictionary>>,
        second: impl Into<Option<&'a Dictionary>>,
    ) -> Result<()> {
        Self::assertSequenceDictionariesEqualWithPrefix(first, second, false)
    }
    pub fn assertSequenceDictionariesEqualWithPrefix<'a>(
        first: impl Into<Option<&'a Dictionary>>,
        second: impl Into<Option<&'a Dictionary>>,
        prefix: bool,
    ) -> Result<()> {
        Self::assertSequenceListsEqualWithPrefix(
            first.into().map(Dictionary::getSequences),
            second.into().map(Dictionary::getSequences),
            prefix,
        )
    }
    pub fn assertSequenceDictionariesEqualWithFiles<'a>(
        first: impl Into<Option<&'a Dictionary>>,
        second: impl Into<Option<&'a Dictionary>>,
        a: impl AsRef<Path>,
        b: impl AsRef<Path>,
    ) -> Result<()> {
        match Self::assertSequenceDictionariesEqual(first, second) {
            Err(Failure::Dictionaries(cause)) => Err(Failure::Dictionaries(
                SequenceListsDifferException::withMessageAndCause(
                    format!(
                        "In files {} and {}",
                        absolute(a.as_ref()),
                        absolute(b.as_ref())
                    ),
                    cause,
                ),
            )),
            result => result,
        }
    }

    pub fn makeCigarStringWithPossibleClipping(
        start: i32,
        read_length: i32,
        reference_length: i32,
    ) -> Result<String> {
        let (left, right) = clipping(start, read_length, reference_length, 0);
        let aligned = read_length.wrapping_sub(left).wrapping_sub(right);
        if aligned < 1 {
            return Err(Failure::sam(
                "Unexpected cigar string with no M op for read.",
            ));
        }
        Ok(format!(
            "{}{aligned}M{}",
            Self::makeSoftClipCigar(left),
            Self::makeSoftClipCigar(right)
        ))
    }
    pub fn makeCigarStringWithIndelPossibleClipping(
        start: i32,
        read_length: i32,
        reference_length: i32,
        position: i32,
        indel: i32,
    ) -> Result<String> {
        let (left, right) = clipping(start, read_length, reference_length, indel);
        if left >= position {
            return Err(SAMRecordError::IllegalState(format!("Soft clipping entire pre-indel match. leftSoftClip: {left}; indelPosition: {position}")).into());
        }
        let before = position.wrapping_sub(left);
        let after = read_length
            .wrapping_sub(position)
            .wrapping_sub(indel.max(0))
            .wrapping_sub(right);
        if after < 1 {
            return Err(Failure::sam(
                "Unexpected cigar string with no M op for read.",
            ));
        }
        let op = if indel > 0 { 'I' } else { 'D' };
        Ok(format!(
            "{}{before}M{}{op}{after}M{}",
            Self::makeSoftClipCigar(left),
            indel.wrapping_abs(),
            Self::makeSoftClipCigar(right)
        ))
    }
    pub fn makeSoftClipCigar(length: i32) -> String {
        if length == 0 {
            String::new()
        } else {
            format!("{length}S")
        }
    }
    /// `countMismatches` of a decoded alignment. A block outside of the bases or of the reference
    /// gives None. Then the caller can count with the record, for the full message.
    pub fn tryCountMismatchesFromCigar(
        bases: &[u8],
        cigar: &Cigar,
        start: i32,
        reference: &[u8],
    ) -> Option<i32> {
        let mut query = 0i32;
        let mut target = start.wrapping_sub(1);
        let mut score = 0i32;
        for e in cigar.getCigarElements() {
            let op = e.getOperator();
            let len = e.getLength();
            if op.isAlignment() {
                score = score.wrapping_add(mismatch_block(bases, reference, query, target, len)?);
            }
            if op.consumesReadBases() {
                query = query.wrapping_add(len);
            }
            if op.consumesReferenceBases() {
                target = target.wrapping_add(len);
            }
        }
        Some(score)
    }

    pub fn countMismatches(read: &SAMRecord, reference: &[u8]) -> Result<i32> {
        Self::countMismatchesWithOptions(read, reference, 0, false, false)
    }
    pub fn countMismatchesAt(read: &SAMRecord, reference: &[u8], offset: i32) -> Result<i32> {
        Self::countMismatchesWithOptions(read, reference, offset, false, false)
    }
    pub fn countMismatchesWithBisulfite(
        read: &SAMRecord,
        reference: &[u8],
        bisulfite: bool,
    ) -> Result<i32> {
        Self::countMismatchesWithOptions(read, reference, 0, bisulfite, false)
    }
    pub fn countMismatchesAtWithBisulfite(
        read: &SAMRecord,
        reference: &[u8],
        offset: i32,
        bisulfite: bool,
    ) -> Result<i32> {
        Self::countMismatchesWithOptions(read, reference, offset, bisulfite, false)
    }
    pub fn countMismatchesWithOptions(
        read: &SAMRecord,
        reference: &[u8],
        offset: i32,
        bisulfite: bool,
        ambiguous: bool,
    ) -> Result<i32> {
        match mismatch_score(read, reference, offset, bisulfite, ambiguous, false) {
            Ok(score) => Ok(score),
            Err(cause) => Err(Failure::Sam(SAMException::withMessageAndCause(
                format!(
                    "Exception counting mismatches for read {}",
                    read.toString()?
                ),
                cause,
            ))),
        }
    }
    pub fn sumQualitiesOfMismatches(read: &SAMRecord, reference: &[u8]) -> Result<i32> {
        Self::sumQualitiesOfMismatchesWithOptions(read, reference, 0, false)
    }
    pub fn sumQualitiesOfMismatchesAt(
        read: &SAMRecord,
        reference: &[u8],
        offset: i32,
    ) -> Result<i32> {
        Self::sumQualitiesOfMismatchesWithOptions(read, reference, offset, false)
    }
    pub fn sumQualitiesOfMismatchesWithOptions(
        read: &SAMRecord,
        reference: &[u8],
        offset: i32,
        bisulfite: bool,
    ) -> Result<i32> {
        mismatch_score(read, reference, offset, bisulfite, false, true)
    }
    pub fn countInsertedBases(cigar: &Cigar) -> i32 {
        count_ops(cigar, |op| op == Op::I)
    }
    pub fn countDeletedBases(cigar: &Cigar) -> i32 {
        count_ops(cigar, |op| op == Op::D)
    }
    pub fn countInsertedBasesInRead(read: &SAMRecord) -> Result<i32> {
        Ok(Self::countInsertedBases(read.getCigar()?))
    }
    pub fn countDeletedBasesInRead(read: &SAMRecord) -> Result<i32> {
        Ok(Self::countDeletedBases(read.getCigar()?))
    }
    pub fn calculateSamNmTag(read: &SAMRecord, reference: &[u8]) -> Result<i32> {
        Self::calculateSamNmTagWithOptions(read, reference, 0, false)
    }
    pub fn calculateSamNmTagAt(read: &SAMRecord, reference: &[u8], offset: i32) -> Result<i32> {
        Self::calculateSamNmTagWithOptions(read, reference, offset, false)
    }
    pub fn calculateSamNmTagWithOptions(
        read: &SAMRecord,
        reference: &[u8],
        offset: i32,
        bisulfite: bool,
    ) -> Result<i32> {
        let mismatches = Self::countMismatchesAtWithBisulfite(read, reference, offset, bisulfite)?;
        Ok(mismatches.wrapping_add(count_ops(read.getCigar()?, |op| {
            matches!(op, Op::I | Op::D)
        })))
    }
    pub fn calculateSamNmTagFromCigar(read: &SAMRecord) -> Result<i32> {
        Ok(count_ops(read.getCigar()?, |op| {
            matches!(op, Op::X | Op::I | Op::D)
        }))
    }

    /// HTSJDK complements only the four canonical bases in either case.
    #[inline]
    pub const fn complement(b: u8) -> u8 {
        match b {
            b'a' => b't',
            b'c' => b'g',
            b'g' => b'c',
            b't' => b'a',
            b'A' => b'T',
            b'C' => b'G',
            b'G' => b'C',
            b'T' => b'A',
            _ => b,
        }
    }
    #[inline]
    pub const fn bisulfiteBasesEqual(read: u8, reference: u8) -> bool {
        Self::bisulfiteBasesEqualOnStrand(false, read, reference)
    }
    #[inline]
    pub const fn bisulfiteBasesEqualOnStrand(negative: bool, read: u8, reference: u8) -> bool {
        Self::basesEqual(read, reference)
            || Self::isBisulfiteConvertedOnStrand(read, reference, negative)
    }
    #[inline]
    pub const fn bisulfiteBasesMatchWithAmbiguity(negative: bool, read: u8, reference: u8) -> bool {
        Self::readBaseMatchesRefBaseWithAmbiguity(read, reference)
            || Self::isBisulfiteConvertedOnStrand(read, reference, negative)
    }
    #[inline]
    pub const fn isBisulfiteConverted(read: u8, reference: u8) -> bool {
        Self::isBisulfiteConvertedOnStrand(read, reference, false)
    }
    #[inline]
    pub const fn isBisulfiteConvertedOnStrand(read: u8, reference: u8, negative: bool) -> bool {
        if negative {
            Self::basesEqual(reference, b'G') && Self::basesEqual(read, b'A')
        } else {
            Self::basesEqual(reference, b'C') && Self::basesEqual(read, b'T')
        }
    }

    /// Expand the reference projection encoded by MD and CIGAR. Inserted
    /// and soft-clipped read positions are represented by '-' and '0'.
    pub fn makeReferenceFromAlignment(
        record: &SAMRecord,
        include_deletions: bool,
    ) -> Result<Vec<u8>> {
        let missing = |what: &str| match record.tryGetReadName() {
            Ok(name) => Failure::sam(format!(
                "Cannot create reference from SAMRecord with no {what}, read: {}",
                name.unwrap_or("null")
            )),
            Err(e) => e.into(),
        };
        let md = record
            .getStringAttribute(SAMTag::MD)?
            .ok_or_else(|| missing("MD tag"))?;
        let cigar = record.getCigarOrNull()?.ok_or_else(|| missing("CIGAR"))?;
        let max_output = count_ops(cigar, |_| true);
        if max_output < 0 {
            return Err(Failure::NegativeArraySize(max_output));
        }
        let mut result = Vec::new();
        let bases = record.tryGetReadBases()?.unwrap_or_default();
        let mut cursor = 0i32;
        let mut saved = 0i32;
        let mut tokens = MdCursor(md);
        for e in cigar.getCigarElements() {
            let len = e.getLength();
            let op = e.getOperator();
            if op == Op::N {
                if include_deletions {
                    extend_run(&mut result, len, b'N')?;
                }
            } else if op.consumesReferenceBases() {
                let mut matched = 0i32;
                while matched < len {
                    if saved > 0 {
                        let run = saved.min(len - matched);
                        for _ in 0..run {
                            result.push(byte(bases, cursor)?);
                            cursor = cursor.wrapping_add(1);
                        }
                        saved -= run;
                        matched += run;
                        continue;
                    }
                    match tokens.next()? {
                        Some(Md::Matches(count)) => saved = count,
                        Some(Md::Mismatch(base)) => {
                            result.push(base);
                            cursor = cursor.wrapping_add(1);
                            matched += 1;
                        }
                        Some(Md::Deletion(deleted)) => {
                            if include_deletions {
                                let end = result.len() + deleted.len();
                                if end > max_output as usize {
                                    return Err(SAMRecordError::Index(format!("arraycopy: last destination index {end} out of bounds for byte[{max_output}]")).into());
                                }
                                result.extend_from_slice(deleted);
                            }
                            matched = matched.wrapping_add(deleted.len() as i32);
                            if matched != len {
                                return Err(Failure::sam(format!("Got a deletion in CIGAR ({cigar}, deletion {len} length) with an unequal ref insertion in MD ({md}, md {matched} length")));
                            }
                            if op != Op::D {
                                return Err(Failure::sam(format!("Got an insertion in MD ({md}) without a corresponding deletion in cigar ({cigar})")));
                            }
                        }
                        None => {
                            let name = record.tryGetReadName()?.unwrap_or("null");
                            return Err(Failure::sam(format!(
                                "Illegal MD pattern: {md} for read {name} with CIGAR {}",
                                record.getCigarString().unwrap_or("null")
                            )));
                        }
                    }
                }
            } else if op.consumesReadBases() {
                extend_run(&mut result, len, if op == Op::S { b'0' } else { b'-' })?;
                cursor = cursor.wrapping_add(len);
            }
        }
        Ok(result)
    }

    pub fn reverseComplementInPlace(bases: &mut [u8]) {
        bases.reverse();
        for b in bases {
            *b = Self::complement(*b);
        }
    }
    pub fn reverseQualities(qualities: &mut [u8]) {
        qualities.reverse();
    }
    pub fn reverse(array: &mut [u8], offset: i32, len: i32) -> Result<()> {
        reverse_range(array, offset, len, false)
    }
    pub fn reverseComplementRange(bases: &mut [u8], offset: i32, len: i32) -> Result<()> {
        reverse_range(bases, offset, len, true)
    }

    pub fn calculateMD5String(data: &[u8]) -> String {
        format!("{:x}", Md5::digest(data))
    }
    pub fn calculateMD5StringRange(data: &[u8], offset: i32, len: i32) -> Result<String> {
        Ok(Self::md5DigestToString(&Self::calculateMD5(
            data, offset, len,
        )?))
    }
    /// BigInteger's positive hexadecimal representation is padded to a
    /// minimum of 32 digits, even for a nonstandard digest length.
    pub fn md5DigestToString(digest: &[u8]) -> String {
        let mut hex = String::new();
        for b in digest {
            let _ = write!(hex, "{b:02x}");
        }
        format!("{:0>32}", hex.trim_start_matches('0'))
    }
    pub fn calculateMD5(data: &[u8], offset: i32, len: i32) -> Result<[u8; 16]> {
        if (data.len() as i32).wrapping_sub(offset) < len {
            return Err(Failure::invalid("Input buffer too short"));
        }
        if len == 0 {
            return Ok(Md5::digest([]).into());
        }
        let bytes = data
            .get(offset as usize..offset.wrapping_add(len) as usize)
            .ok_or_else(|| SAMRecordError::Index(String::new()))?;
        Ok(Md5::digest(bytes).into())
    }

    /// Render the MD tag and count substitutions plus inserted or deleted
    /// bases. A reference slice can start at any zero-based genomic offset.
    pub fn calculateMdAndNm(
        elements: &[CigarElement],
        read: &[u8],
        reference: &[u8],
        ref_offset: i32,
        alignment_start: i32,
    ) -> Result<Tuple<String, i32>> {
        let mut ref_pos = alignment_start.wrapping_sub(1).wrapping_sub(ref_offset);
        let mut read_pos = 0i32;
        let mut matches = 0i32;
        let mut nm = 0i32;
        let mut md = String::new();
        'cigar: for element in elements {
            let n = element.getLength();
            let op = element.getOperator();
            match op {
                Op::M | Op::EQ | Op::X => {
                    for i in 0..n {
                        let ri = ref_pos.wrapping_add(i);
                        if ri >= reference.len() as i32 {
                            break 'cigar;
                        }
                        let a = byte(read, read_pos.wrapping_add(i))?;
                        let b = byte(reference, ri)?;
                        if checked_mask(a)? == checked_mask(b)? || a == 0 {
                            matches = matches.wrapping_add(1);
                        } else {
                            let _ = write!(md, "{matches}{}", char::from(b));
                            matches = 0;
                            nm = nm.wrapping_add(1);
                        }
                    }
                    ref_pos = ref_pos.wrapping_add(n);
                    read_pos = read_pos.wrapping_add(n);
                }
                Op::D => {
                    let _ = write!(md, "{matches}^");
                    matches = 0;
                    for i in 0..n {
                        let ri = ref_pos.wrapping_add(i);
                        if ri >= reference.len() as i32 {
                            break 'cigar;
                        }
                        let b = byte(reference, ri)?;
                        if b == 0 {
                            break 'cigar;
                        }
                        if b > 127 {
                            return Err(Failure::invalid(format!(
                                "Not a valid Unicode code point: 0x{:X}",
                                i32::from(b as i8)
                            )));
                        }
                        md.push(char::from(b));
                    }
                    ref_pos = ref_pos.wrapping_add(n);
                    nm = nm.wrapping_add(n);
                }
                Op::I | Op::S => {
                    read_pos = read_pos.wrapping_add(n);
                    if op == Op::I {
                        nm = nm.wrapping_add(n);
                    }
                }
                Op::N => ref_pos = ref_pos.wrapping_add(n),
                Op::H | Op::P => {}
            }
        }
        let _ = write!(md, "{matches}");
        Ok(Tuple::new(md, nm))
    }
    pub fn calculateMdAndNmTags(
        record: &mut SAMRecord,
        reference: &[u8],
        calc_md: bool,
        calc_nm: bool,
    ) -> Result<()> {
        if !calc_md && !calc_nm {
            return Ok(());
        }
        let tags = Self::calculateMdAndNm(
            record.getCigar()?.getCigarElements(),
            record.tryGetReadBases()?.unwrap_or_default(),
            reference,
            0,
            record.getAlignmentStart(),
        )?;
        if calc_md {
            record.setAttribute(SAMTag::MD, SAMTagValue::String(tags.a))?;
        }
        if calc_nm {
            record.setAttribute(SAMTag::NM, SAMTagValue::Integer(tags.b))?;
        }
        Ok(())
    }

    pub const fn upperCase(base: u8) -> u8 {
        if (base as i8) >= b'a' as i8 {
            base - 32
        } else {
            base
        }
    }
    pub fn upperCaseInPlace(bases: &mut [u8]) -> &mut [u8] {
        for b in bases.iter_mut() {
            *b = Self::upperCase(*b);
        }
        bases
    }

    /// The upstream breadth-first queue moves the first complete word
    /// to the end. Generate words in that order without retaining prefixes.
    pub fn generateAllKmers(length: i32) -> Result<Vec<Vec<u8>>> {
        if length < 0 {
            return Err(Failure::NegativeArraySize(length));
        }
        let total = 4_usize
            .checked_pow(length as u32)
            .ok_or(Failure::Capacity)?;
        let mut words = Vec::new();
        words
            .try_reserve_exact(total)
            .map_err(|_| Failure::Capacity)?;
        for index in 1..=total {
            let mut code = index % total;
            let mut word = vec![0; length as usize];
            for b in word.iter_mut().rev() {
                *b = Self::VALID_BASES_UPPER[code & 3];
                code >>= 2;
            }
            words.push(word);
        }
        Ok(words)
    }
    pub fn getSamReadNameFromFastqHeader(header: &str) -> &str {
        let mut name = header.split_once(' ').map_or(header, |(name, _)| name);
        while let Some(shorter) = name
            .strip_suffix(FastqConstants::FIRST_OF_PAIR)
            .or_else(|| name.strip_suffix(FastqConstants::SECOND_OF_PAIR))
        {
            name = shorter;
        }
        name
    }
    /// Pass a bounded generator with the contract of Random.nextInt(bound).
    /// Reusing the same mutable generator preserves its state between calls.
    pub fn getRandomBases(random: &mut impl FnMut(i32) -> i32, length: i32) -> Result<Vec<u8>> {
        if length < 0 {
            return Err(Failure::invalid("length must be non-negative"));
        }
        let mut out = Vec::new();
        extend_run(&mut out, length, 0)?;
        Self::getRandomBasesInto(random, length, &mut out)?;
        Ok(out)
    }
    pub fn getRandomBasesInto(
        random: &mut impl FnMut(i32) -> i32,
        length: i32,
        bases: &mut [u8],
    ) -> Result<()> {
        if length < 0 {
            return Err(Failure::invalid("length must be non-negative"));
        }
        let target = bases
            .get_mut(..length as usize)
            .ok_or_else(|| Failure::invalid("length must no larger than size of input array"))?;
        for b in target {
            *b = byte(&Self::VALID_BASES_UPPER, random(4))?;
        }
        Ok(())
    }
}

fn clipping(start: i32, length: i32, reference: i32, indel: i32) -> (i32, i32) {
    let left = if start < 1 {
        1i32.wrapping_sub(start)
    } else {
        0
    };
    let end = start.wrapping_add(length).wrapping_sub(indel);
    let right = if end > reference.wrapping_add(1) {
        end.wrapping_sub(reference).wrapping_sub(1)
    } else {
        0
    };
    (left, right)
}

fn count_ops(cigar: &Cigar, include: impl Fn(Op) -> bool) -> i32 {
    cigar
        .getCigarElements()
        .iter()
        .filter(|e| include(e.getOperator()))
        .fold(0i32, |total, e| total.wrapping_add(e.getLength()))
}

fn mismatch_block(
    bases: &[u8],
    reference: &[u8],
    query: i32,
    target: i32,
    len: i32,
) -> Option<i32> {
    let range = |start: i32| -> Option<std::ops::Range<usize>> {
        Some(usize::try_from(start).ok()?..usize::try_from(start.checked_add(len)?).ok()?)
    };
    let (q, r) = (bases.get(range(query)?)?, reference.get(range(target)?)?);
    // Java's basesEqual tells equal bytes from 127 on apart.
    if q == r && q.iter().all(|&base| base < 127) {
        return Some(0);
    }
    let equal = |(&a, &b): &(&u8, &u8)| (a == b && a < 127) || SequenceUtil::basesEqual(a, b);
    Some(q.iter().zip(r).filter(|pair| !equal(pair)).count() as i32)
}

const RUN: usize = 16;
// Equivalence: EQH-MISMATCH-RUNS
/// Whether `RUN` bases from the two positions exist, have equal bytes and are valid bases.
#[inline]
fn equal_run(read: &[u8], query: i32, reference: &[u8], target: i32) -> bool {
    let run = |bases: &[u8], start: i32| -> Option<[u8; RUN]> {
        let start = usize::try_from(start).ok()?;
        bases.get(start..)?.first_chunk().copied()
    };
    let (Some(a), Some(b)) = (run(read, query), run(reference, target)) else {
        return false;
    };
    a == b && a.iter().fold(true, |valid, &base| valid & (base < 127))
}
// Equivalence: EQH-MISMATCH-RUNS
fn mismatch_score(
    read: &SAMRecord,
    reference: &[u8],
    offset: i32,
    bisulfite: bool,
    ambiguous: bool,
    qualities: bool,
) -> Result<i32> {
    let mut score = 0i32;
    let bases = read.tryGetReadBases()?.unwrap_or_default();
    // Counting mismatches reads only SEQ. A shallow clone of a BAM record
    // must still be able to decode QUAL independently after that operation.
    let quals = if qualities {
        let values = read.tryGetBaseQualities()?.unwrap_or_default();
        // This check follows both getters in sumQualitiesOfMismatches.
        if read.getAlignmentStart() <= offset {
            return Err(Failure::invalid(format!(
                "read.getAlignmentStart({}) <= referenceOffset({offset})",
                read.getAlignmentStart()
            )));
        }
        values
    } else {
        &[]
    };
    let negative = read.getReadNegativeStrandFlag();
    for block in read.getAlignmentBlocks()? {
        let query = block.getReadStart().wrapping_sub(1);
        let target = block
            .getReferenceStart()
            .wrapping_sub(1)
            .wrapping_sub(offset);
        let length = block.getLength();
        let mut i = 0;
        while i < length {
            let q = query.wrapping_add(i);
            let r = target.wrapping_add(i);
            // Equal bytes below 127 match in each of the four modes, so a run of them adds nothing.
            if length - i >= RUN as i32 && equal_run(bases, q, reference, r) {
                i += RUN as i32;
                continue;
            }
            i += 1;
            let a = byte(bases, q)?;
            let b = byte(reference, r)?;
            let matches = match (bisulfite, ambiguous) {
                (false, false) => SequenceUtil::basesEqual(a, b),
                (false, true) => SequenceUtil::readBaseMatchesRefBaseWithAmbiguity(a, b),
                (true, false) => SequenceUtil::bisulfiteBasesEqualOnStrand(negative, a, b),
                (true, true) => SequenceUtil::bisulfiteBasesMatchWithAmbiguity(negative, a, b),
            };
            if !matches {
                let value = if qualities {
                    i32::from(byte(quals, q)? as i8)
                } else {
                    1
                };
                score = score.wrapping_add(value);
            }
        }
    }
    Ok(score)
}

fn extend_run(buffer: &mut Vec<u8>, length: i32, value: u8) -> Result<()> {
    let n = length as usize;
    let end = buffer.len().checked_add(n).ok_or(Failure::Capacity)?;
    if end > i32::MAX as usize - 2 {
        return Err(Failure::Capacity);
    }
    buffer.try_reserve(n).map_err(|_| Failure::Capacity)?;
    buffer.resize(end, value);
    Ok(())
}
fn reverse_range(array: &mut [u8], offset: i32, len: i32, complement: bool) -> Result<()> {
    let transform = |b| {
        if complement {
            SequenceUtil::complement(b)
        } else {
            b
        }
    };
    let mut i = offset;
    let mut j = offset.wrapping_add(len.wrapping_sub(1));
    while i < j {
        let left = transform(byte(array, i)?);
        let right = transform(byte(array, j)?);
        array[i as usize] = right;
        array[j as usize] = left;
        i = i.wrapping_add(1);
        j = j.wrapping_sub(1);
    }
    if len % 2 == 1 {
        let middle = transform(byte(array, i)?);
        array[i as usize] = middle;
    }
    Ok(())
}

// An MD token must begin exactly where the preceding token ended.
enum Md<'a> {
    Matches(i32),
    Mismatch(u8),
    Deletion(&'a [u8]),
}
struct MdCursor<'a>(&'a str);
impl<'a> MdCursor<'a> {
    fn next(&mut self) -> Result<Option<Md<'a>>> {
        let Some(&first) = self.0.as_bytes().first() else {
            return Ok(None);
        };
        if first.is_ascii_digit() {
            let length = self.0.bytes().take_while(u8::is_ascii_digit).count();
            let (digits, rest) = self.0.split_at(length);
            self.0 = rest;
            let count = digits
                .parse::<i32>()
                .map_err(|_| Failure::NumberFormat(format!("For input string: \"{digits}\"")))?;
            Ok(Some(Md::Matches(count)))
        } else if SequenceUtil::isUpperACGTN(first.to_ascii_uppercase()) {
            self.0 = &self.0[1..];
            Ok(Some(Md::Mismatch(first)))
        } else if first == b'^' {
            let after = &self.0[1..];
            let length = after
                .bytes()
                .take_while(|b| SequenceUtil::isUpperACGTN(b.to_ascii_uppercase()))
                .count();
            if length == 0 {
                return Ok(None);
            }
            let (deleted, rest) = after.split_at(length);
            self.0 = rest;
            Ok(Some(Md::Deletion(deleted.as_bytes())))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loop of HTSJDK. `None` stands for an index out of bounds.
    fn single_bases(
        read: &SAMRecord,
        reference: &[u8],
        bisulfite: bool,
        ambiguous: bool,
    ) -> Option<i32> {
        let bases = read.getReadBases().unwrap();
        let negative = read.getReadNegativeStrandFlag();
        let mut count = 0;
        for block in read.getAlignmentBlocks().unwrap() {
            for i in 0..block.getLength() {
                let a = *bases.get((block.getReadStart() - 1 + i) as usize)?;
                let b = *reference.get((block.getReferenceStart() - 1 + i) as usize)?;
                let equal = if ambiguous {
                    SequenceUtil::readBaseMatchesRefBaseWithAmbiguity(a, b)
                } else {
                    SequenceUtil::basesEqual(a, b)
                };
                let converted =
                    bisulfite && SequenceUtil::isBisulfiteConvertedOnStrand(a, b, negative);
                count += i32::from(!equal && !converted);
            }
        }
        Some(count)
    }

    #[test]
    fn skipped_runs_have_no_mismatch_and_no_failure() {
        let mut seed = 3_u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        let mut failures = 0;
        for round in 0..3000 {
            let alphabet = b"ACGTNacgtn.RYSWKMBDHV=\x7f\x80\xff";
            let letters = [4, 10, alphabet.len()][round % 3];
            let reference: Vec<_> = (0..random(200))
                .map(|_| alphabet[random(letters)])
                .collect();
            let (head, gap, tail) = (1 + random(60), 1 + random(5), 1 + random(60));
            let start = random(100);
            let length = head + tail - if random(8) == 0 { 1 + random(tail) } else { 0 };
            let bases = (0..length).map(|i| {
                let at = start + i + if i < head { 0 } else { gap };
                let copy = reference.get(at).copied().unwrap_or(b'A');
                if random(30) == 0 {
                    alphabet[random(letters)]
                } else {
                    copy
                }
            });
            let mut read = SAMRecord::new(None);
            read.setReadBases(bases.collect::<Vec<_>>());
            read.setReadName(Some("read"));
            read.setFlags(16 * (round as i32 % 2));
            read.setAlignmentStart(start as i32 + 1);
            read.setCigarString(format!("{head}M{gap}D{tail}M").as_str());
            for (bisulfite, ambiguous) in
                [(false, false), (false, true), (true, false), (true, true)]
            {
                let expected = single_bases(&read, &reference, bisulfite, ambiguous);
                let actual = SequenceUtil::countMismatchesWithOptions(
                    &read, &reference, 0, bisulfite, ambiguous,
                );
                assert_eq!(actual.ok(), expected);
                failures += usize::from(expected.is_none());
            }
            let count = SequenceUtil::tryCountMismatchesFromCigar(
                read.getReadBases().unwrap(),
                read.getCigar().unwrap(),
                read.getAlignmentStart(),
                &reference,
            );
            assert_eq!(count, single_bases(&read, &reference, false, false));
        }
        assert!(failures > 100, "{failures}");
    }

    #[test]
    fn the_table_holds_the_mask_of_every_byte() {
        for base in 0..=u8::MAX {
            assert_eq!(mask(base), iupac_mask(base));
        }
    }
}
