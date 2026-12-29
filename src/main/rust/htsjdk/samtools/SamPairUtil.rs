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

//! Orientation, insert sizes and coordinated updates to both ends of a SAM pair.
#![allow(non_snake_case)]

use super::{
    util::{CloseableIterator, CoordMath, IteratorError, PeekableIterator},
    SAMAttributeError, SAMException, SAMFileHeader, SAMRecord, SAMRecordError, SAMTag, SAMTagValue,
    TextCigarCodec,
};
use std::{
    borrow::{Borrow, BorrowMut},
    collections::VecDeque,
    fmt,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PairOrientation {
    FR,
    RF,
    TANDEM,
}
impl PairOrientation {
    pub const fn values() -> &'static [Self] {
        &[Self::FR, Self::RF, Self::TANDEM]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::FR => "FR",
            Self::RF => "RF",
            Self::TANDEM => "TANDEM",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|v| v.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.samtools.SamPairUtil.PairOrientation.{name}")
            })
    }
}
impl fmt::Display for PairOrientation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug)]
pub enum SamPairError {
    Sam(SAMException),
    Record(SAMRecordError),
}
impl SamPairError {
    fn sam(text: impl Into<String>) -> Self {
        Self::Sam(SAMException::withMessage(text))
    }
    fn invalid(text: String) -> Self {
        Self::Record(SAMRecordError::IllegalArgument(text))
    }
    fn empty() -> Self {
        Self::Record(SAMRecordError::IllegalState(
            "Unexpectedly found an empty record list".into(),
        ))
    }
    fn null_name() -> Self {
        Self::Record(SAMRecordError::NullPointer(
        "Cannot invoke \"String.equals(Object)\" because the return value of \"htsjdk.samtools.SAMRecord.getReadName()\" is null".into()))
    }
    pub fn className(&self) -> &'static str {
        match self {
            Self::Sam(e) => e.getClassName(),
            Self::Record(e) => e.className(),
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::Sam(e) => e.getMessage().unwrap_or(""),
            Self::Record(e) => e.getMessage(),
        }
    }
    pub fn getMessageOrNull(&self) -> Option<&str> {
        match self {
            Self::Sam(e) => e.getMessage(),
            Self::Record(e) => e.getMessageOrNull(),
        }
    }
}
impl From<SAMRecordError> for SamPairError {
    fn from(e: SAMRecordError) -> Self {
        Self::Record(e)
    }
}
impl From<SAMAttributeError> for SamPairError {
    fn from(e: SAMAttributeError) -> Self {
        Self::Record(e.into())
    }
}
impl fmt::Display for SamPairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for SamPairError {}
type PairResult<T> = Result<T, SamPairError>;

#[derive(Clone, Copy, Debug, Default)]
pub struct SamPairUtil;

impl SamPairUtil {
    pub const fn new() -> Self {
        Self
    }

    /// Compare 5' coordinates. A tie is FR. For a forward read, prefer
    /// the mate CIGAR over the insert size when both are available.
    pub fn getPairOrientation(record: &SAMRecord) -> PairResult<PairOrientation> {
        let reverse = record.getReadNegativeStrandFlag();
        // Only the text of an error needs the name, which can be impossible to decode.
        let name = || Ok::<_, SamPairError>(record.tryGetReadName()?.unwrap_or("null"));
        if record.getReadUnmappedFlag()
            || !record.getReadPairedFlag()
            || record.getMateUnmappedFlag()?
        {
            let name = name()?;
            return Err(SamPairError::invalid(format!("Invalid SAMRecord: {name}. This method only works for SAMRecords that are paired reads with both reads aligned.")));
        }
        if record.getReferenceIndex()? != record.getMateReferenceIndex()? {
            let name = name()?;
            return Err(SamPairError::invalid(format!(
                "Invalid SAMRecord: {name}. This method only works for SAMRecords that are paired reads with both reads aligned to the same reference. Found difference references:{} and {}.",
                record.getReferenceName(),record.getMateReferenceName())));
        }
        if reverse == record.getMateNegativeStrandFlag()? {
            return Ok(PairOrientation::TANDEM);
        }
        let (forward_five, reverse_five) = if reverse {
            (record.getMateAlignmentStart(), record.getAlignmentEnd()?)
        } else {
            let start = record.getAlignmentStart();
            let end = match record.getStringAttribute(SAMTag::MC)? {
                Some(text) => {
                    let cigar = TextCigarCodec::decode(text).map_err(|msg| {
                        if msg.starts_with("Index ") {
                            SAMRecordError::Index(msg)
                        } else {
                            SAMRecordError::IllegalArgument(msg)
                        }
                    })?;
                    CoordMath::getEnd(record.getMateAlignmentStart(), cigar.getReferenceLength())
                }
                None => CoordMath::getEnd(start, record.getInferredInsertSize()),
            };
            (start, end)
        };
        Ok(if forward_five <= reverse_five {
            PairOrientation::FR
        } else {
            PairOrientation::RF
        })
    }
    pub fn isProperPair(
        first: &SAMRecord,
        second: &SAMRecord,
        expected: &[PairOrientation],
    ) -> PairResult<bool> {
        if first.getReadUnmappedFlag()
            || second.getReadUnmappedFlag()
            || first.getReferenceName() == SAMRecord::NO_ALIGNMENT_REFERENCE_NAME
            || first.getReferenceName() != second.getReferenceName()
        {
            return Ok(false);
        }
        Ok(expected.contains(&Self::getPairOrientation(first)?))
    }
    pub fn assertMate<'a, 'b>(
        first: impl Into<Option<&'a SAMRecord>>,
        second: impl Into<Option<&'b SAMRecord>>,
    ) -> PairResult<()> {
        let first = first.into().ok_or_else(|| {
            SamPairError::sam("First record does not exist - cannot perform mate assertion!")
        })?;
        let Some(second) = second.into() else {
            return Err(SamPairError::sam(format!(
                "{} is missing its mate",
                first.toString()?
            )));
        };
        if !first.getReadPairedFlag() {
            return Err(SamPairError::sam(format!(
                "First record is not marked as paired: {}",
                first.toString()?
            )));
        }
        if !second.getReadPairedFlag() {
            return Err(SamPairError::sam(format!(
                "Second record is not marked as paired: {}",
                second.toString()?
            )));
        }
        if !first.getFirstOfPairFlag()? {
            return Err(SamPairError::sam(format!(
                "First record is not marked as first of pair: {}",
                first.toString()?
            )));
        }
        if !second.getSecondOfPairFlag()? {
            return Err(SamPairError::sam(format!(
                "Second record is not marked as second of pair: {}",
                second.toString()?
            )));
        }
        let name = first
            .tryGetReadName()?
            .ok_or_else(SamPairError::null_name)?;
        if Some(name) != second.tryGetReadName()? {
            return Err(SamPairError::sam(format!(
                "First [{name}] and Second [{}] readnames do not match!",
                second.tryGetReadName()?.unwrap_or("null")
            )));
        }
        Ok(())
    }
    pub fn obtainAssertedMate<I>(records: &mut I, first: &SAMRecord) -> PairResult<I::Item>
    where
        I: Iterator,
        I::Item: Borrow<SAMRecord>,
    {
        let Some(mate) = records.next() else {
            return Err(SamPairError::sam(format!(
                "Second record does not exist: {}",
                first.tryGetReadName()?.unwrap_or("null")
            )));
        };
        Self::assertMate(first, Borrow::<SAMRecord>::borrow(&mate))?;
        Ok(mate)
    }

    /// Signed, inclusive distance between the two 5' ends. Distinct
    /// references and either end being unmapped both produce zero.
    pub fn computeInsertSize(first: &SAMRecord, second: &SAMRecord) -> PairResult<i32> {
        if first.getReadUnmappedFlag()
            || second.getReadUnmappedFlag()
            || first.getReferenceName() != second.getReferenceName()
        {
            return Ok(0);
        }
        fn five(r: &SAMRecord) -> Result<i32, SAMRecordError> {
            if r.getReadNegativeStrandFlag() {
                r.getAlignmentEnd()
            } else {
                Ok(r.getAlignmentStart())
            }
        }
        let a = five(first)?;
        let b = five(second)?;
        Ok(b.wrapping_sub(a).wrapping_add(if b >= a { 1 } else { -1 }))
    }

    fn copyMate(r: &mut SAMRecord, mate: &SAMRecord) -> PairResult<()> {
        r.setMateReferenceIndex(mate.getReferenceIndex()?)?;
        r.setMateAlignmentStart(mate.getAlignmentStart());
        r.setMateNegativeStrandFlag(mate.getReadNegativeStrandFlag());
        r.setMateUnmappedFlag(mate.getReadUnmappedFlag());
        Ok(())
    }
    fn mateCigar(r: &mut SAMRecord, mate: &SAMRecord, set: bool) -> PairResult<()> {
        let value = if set && !mate.getReadUnmappedFlag() {
            mate.tryGetCigarString()?.map(SAMTagValue::from)
        } else {
            None
        };
        r.setAttribute(SAMTag::MC, value)?;
        Ok(())
    }
    fn clearUnmapped(r: &mut SAMRecord, other_negative: bool) -> PairResult<()> {
        r.setReferenceIndex(SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX)?;
        r.setAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
        r.setMateReferenceIndex(SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX)?;
        r.setMateAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
        r.setMateNegativeStrandFlag(other_negative);
        r.setMateUnmappedFlag(true);
        r.setAttribute(SAMTag::MQ, None)?;
        r.setAttribute(SAMTag::MC, None)?;
        r.setInferredInsertSize(0);
        Ok(())
    }
    fn placeUnmapped(
        mapped: &mut SAMRecord,
        unmapped: &mut SAMRecord,
        set: bool,
    ) -> PairResult<()> {
        unmapped.setReferenceIndex(mapped.getReferenceIndex()?)?;
        unmapped.setAlignmentStart(mapped.getAlignmentStart());
        Self::copyMate(mapped, unmapped)?;
        mapped.setAttribute(SAMTag::MQ, None)?;
        mapped.setAttribute(SAMTag::MC, None)?;
        mapped.setInferredInsertSize(0);
        Self::copyMate(unmapped, mapped)?;
        unmapped.setAttribute(SAMTag::MQ, SAMTagValue::Integer(mapped.getMappingQuality()))?;
        Self::mateCigar(unmapped, mapped, set)?;
        unmapped.setInferredInsertSize(0);
        Ok(())
    }
    pub fn setMateInfo(first: &mut SAMRecord, second: &mut SAMRecord) -> PairResult<()> {
        Self::setMateInfoWithCigar(first, second, false)
    }
    /// For a private mapped pair being written directly to BAM. Keep all
    /// ordinary mate field operations and fall back as a pair when either
    /// record requires the checked general tag decoder.
    pub fn setMateInfoForBamOutput(
        first: &mut SAMRecord,
        second: &mut SAMRecord,
        set_cigar: bool,
    ) -> PairResult<()> {
        Self::setMateInfoForBamOutputWithBuffer(first, second, set_cigar, &mut Vec::new())
    }

    // Equivalence: EQH-MATE-TAGS
    /// Reuse the tag staging space across consecutive private pairs. Both
    /// replacements must succeed before either record's tags are changed.
    pub fn setMateInfoForBamOutputWithBuffer(
        first: &mut SAMRecord,
        second: &mut SAMRecord,
        set_cigar: bool,
        scratch: &mut Vec<u8>,
    ) -> PairResult<()> {
        if first.getReadUnmappedFlag() || second.getReadUnmappedFlag() {
            return Self::setMateInfoWithCigar(first, second, set_cigar);
        }
        let Some((left, right)) = first.stage_mate_tags(second, set_cigar, scratch) else {
            return Self::setMateInfoWithCigar(first, second, set_cigar);
        };
        Self::copyMate(first, second)?;
        Self::copyMate(second, first)?;
        if first.commit_mate_tags(left) && second.commit_mate_tags(right) {
            return Self::set_insert_sizes(first, second);
        }
        Self::setMateInfoWithCigar(first, second, set_cigar)
    }
    pub fn setMateInfoWithCigar(
        first: &mut SAMRecord,
        second: &mut SAMRecord,
        setMateCigar: bool,
    ) -> PairResult<()> {
        match (first.getReadUnmappedFlag(), second.getReadUnmappedFlag()) {
            (false, false) => {
                Self::copyMate(first, second)?;
                first.setAttribute(SAMTag::MQ, SAMTagValue::Integer(second.getMappingQuality()))?;
                Self::copyMate(second, first)?;
                second.setAttribute(SAMTag::MQ, SAMTagValue::Integer(first.getMappingQuality()))?;
                Self::mateCigar(first, second, setMateCigar)?;
                Self::mateCigar(second, first, setMateCigar)?;
            }
            (true, true) => {
                Self::clearUnmapped(first, second.getReadNegativeStrandFlag())?;
                Self::clearUnmapped(second, first.getReadNegativeStrandFlag())?;
            }
            (false, true) => Self::placeUnmapped(first, second, setMateCigar)?,
            (true, false) => Self::placeUnmapped(second, first, setMateCigar)?,
        }
        Self::set_insert_sizes(first, second)
    }
    fn set_insert_sizes(first: &mut SAMRecord, second: &mut SAMRecord) -> PairResult<()> {
        let size = Self::computeInsertSize(first, second)?;
        first.setInferredInsertSize(size);
        second.setInferredInsertSize(size.wrapping_neg());
        Ok(())
    }
    #[deprecated(note = "Use setMateInfo")]
    pub fn setMateInfoWithHeader(
        a: &mut SAMRecord,
        b: &mut SAMRecord,
        _header: Option<&SAMFileHeader>,
    ) -> PairResult<()> {
        Self::setMateInfo(a, b)
    }
    #[deprecated(note = "Use setMateInfoWithCigar")]
    pub fn setMateInfoWithHeaderAndCigar(
        a: &mut SAMRecord,
        b: &mut SAMRecord,
        _header: Option<&SAMFileHeader>,
        set: bool,
    ) -> PairResult<()> {
        Self::setMateInfoWithCigar(a, b, set)
    }
    pub fn setMateInformationOnSupplementalAlignment(
        supplemental: &mut SAMRecord,
        mate: &SAMRecord,
    ) -> PairResult<()> {
        Self::setMateInformationOnSupplementalAlignmentWithCigar(supplemental, mate, false)
    }
    pub fn setMateInformationOnSupplementalAlignmentWithCigar(
        supplemental: &mut SAMRecord,
        mate: &SAMRecord,
        setMateCigar: bool,
    ) -> PairResult<()> {
        Self::copyMate(supplemental, mate)?;
        supplemental.setInferredInsertSize(mate.getInferredInsertSize().wrapping_neg());
        Self::mateCigar(supplemental, mate, setMateCigar)?;
        supplemental.setAttribute(SAMTag::MQ, SAMTagValue::Integer(mate.getMappingQuality()))?;
        Ok(())
    }
    pub fn setProperPairAndMateInfo(
        first: &mut SAMRecord,
        second: &mut SAMRecord,
        expected: &[PairOrientation],
    ) -> PairResult<()> {
        Self::setProperPairAndMateInfoWithCigar(first, second, expected, false)
    }
    pub fn setProperPairAndMateInfoWithCigar(
        first: &mut SAMRecord,
        second: &mut SAMRecord,
        expected: &[PairOrientation],
        addMateCigar: bool,
    ) -> PairResult<()> {
        Self::setMateInfoWithCigar(first, second, addMateCigar)?;
        Self::setProperPairFlags(first, second, expected)
    }
    #[deprecated(note = "Use setProperPairAndMateInfo")]
    pub fn setProperPairAndMateInfoWithHeader(
        a: &mut SAMRecord,
        b: &mut SAMRecord,
        _header: Option<&SAMFileHeader>,
        expected: &[PairOrientation],
    ) -> PairResult<()> {
        Self::setProperPairAndMateInfo(a, b, expected)
    }
    #[deprecated(note = "Use setProperPairAndMateInfoWithCigar")]
    pub fn setProperPairAndMateInfoWithHeaderAndCigar(
        a: &mut SAMRecord,
        b: &mut SAMRecord,
        _header: Option<&SAMFileHeader>,
        expected: &[PairOrientation],
        set: bool,
    ) -> PairResult<()> {
        Self::setProperPairAndMateInfoWithCigar(a, b, expected, set)
    }
    pub fn setProperPairFlags(
        first: &mut SAMRecord,
        second: &mut SAMRecord,
        expected: &[PairOrientation],
    ) -> PairResult<()> {
        let proper = Self::isProperPair(first, second, expected)?;
        first.setProperPairFlag(proper);
        second.setProperPairFlag(proper);
        Ok(())
    }
}

/// Update consecutive query-name groups in their original order. The source
/// may yield owned records or mutable references to records in a collection.
/// Only one group plus a lookahead record is held at any time.
pub struct SetMateInfoIterator<I: Iterator> {
    source: PeekableIterator<I>,
    records: VecDeque<I::Item>,
    set_mate_cigar: bool,
    ignore_missing_mates: bool,
    count: i64,
}

impl<I> SetMateInfoIterator<I>
where
    I: Iterator,
    I::Item: BorrowMut<SAMRecord>,
{
    pub fn new(source: I) -> Self {
        Self::withOptions(source, true, false)
    }
    pub fn withMateCigar(source: I, setMateCigar: bool) -> Self {
        Self::withOptions(source, setMateCigar, false)
    }
    pub fn withOptions(source: I, setMateCigar: bool, ignoreMissingMates: bool) -> Self {
        Self::fromPeekable(
            PeekableIterator::new(source),
            setMateCigar,
            ignoreMissingMates,
        )
    }
    pub fn fromPeekable(
        source: PeekableIterator<I>,
        setMateCigar: bool,
        ignoreMissingMates: bool,
    ) -> Self {
        Self {
            source,
            records: VecDeque::new(),
            set_mate_cigar: setMateCigar,
            ignore_missing_mates: ignoreMissingMates,
            count: 0,
        }
    }
    pub fn getNumMateCigarsAdded(&self) -> i64 {
        self.count
    }
    pub fn hasNext(&self) -> bool {
        !self.records.is_empty() || self.source.hasNext()
    }
    pub fn close(&mut self) {
        self.source.close();
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        self.source.remove()
    }

    fn advance(&mut self) -> PairResult<()> {
        if !self.records.is_empty() {
            return Ok(());
        }
        let (mut first, mut second) = (None, None);
        let mut supplemental = false;
        while let Some(candidate) = self.source.peek() {
            let name = Borrow::<SAMRecord>::borrow(candidate)
                .tryGetReadName()?
                .ok_or_else(SamPairError::null_name)?;
            if self
                .records
                .front()
                .is_some_and(|r| Borrow::<SAMRecord>::borrow(r).getReadName() != Some(name))
            {
                break;
            }
            let item = self.source.next().ok_or_else(SamPairError::empty)?;
            let record = Borrow::<SAMRecord>::borrow(&item);
            if record.getReadPairedFlag() {
                if !record.isSecondaryOrSupplementary() {
                    let position = self.records.len();
                    let duplicate = if record.getFirstOfPairFlag()? {
                        first.replace(position).map(|_| "first")
                    } else if record.getSecondOfPairFlag()? {
                        second.replace(position).map(|_| "second")
                    } else {
                        None
                    };
                    if let Some(which) = duplicate {
                        return Err(SamPairError::sam(format!("Found two records that are paired, not supplementary, and {which} of the pair: {}",
                            record.tryGetReadName()?.unwrap_or("null"))));
                    }
                }
                supplemental |= record.getSupplementaryAlignmentFlag();
            }
            self.records.push_back(item);
        }
        let group = self.records.make_contiguous();
        match (first, second) {
            (Some(a), Some(b)) => {
                let [left, right] = group
                    .get_disjoint_mut([a, b])
                    .map_err(|_| SamPairError::empty())?;
                SamPairUtil::setMateInfoWithCigar(
                    left.borrow_mut(),
                    right.borrow_mut(),
                    self.set_mate_cigar,
                )?;
                if self.set_mate_cigar {
                    self.count = self.count.wrapping_add(2);
                }
                if supplemental {
                    for i in 0..group.len() {
                        let r = Borrow::<SAMRecord>::borrow(&group[i]);
                        if !r.getReadPairedFlag() || !r.getSupplementaryAlignmentFlag() {
                            continue;
                        }
                        let mate = if r.getFirstOfPairFlag()? { b } else { a };
                        let [supp, primary] = group
                            .get_disjoint_mut([i, mate])
                            .map_err(|_| SamPairError::empty())?;
                        SamPairUtil::setMateInformationOnSupplementalAlignmentWithCigar(
                            supp.borrow_mut(),
                            Borrow::<SAMRecord>::borrow(primary),
                            self.set_mate_cigar,
                        )?;
                        // The upstream count includes supplementary records even
                        // when the caller requested removal of the MC tags.
                        self.count = self.count.wrapping_add(1);
                    }
                }
            }
            (Some(i), None) | (None, Some(i)) if !self.ignore_missing_mates => {
                let which = if first.is_some() { "second" } else { "first" };
                let name = Borrow::<SAMRecord>::borrow(&group[i])
                    .tryGetReadName()?
                    .unwrap_or("null");
                return Err(SamPairError::sam(format!(
                    "Missing {which} read of pair: {name}"
                )));
            }
            _ => (),
        }
        Ok(())
    }
    pub fn peek(&mut self) -> PairResult<&SAMRecord> {
        self.advance()?;
        self.records
            .front()
            .map(Borrow::<SAMRecord>::borrow)
            .ok_or_else(SamPairError::empty)
    }
    pub fn peekMut(&mut self) -> PairResult<&mut SAMRecord> {
        self.advance()?;
        self.records
            .front_mut()
            .map(BorrowMut::<SAMRecord>::borrow_mut)
            .ok_or_else(SamPairError::empty)
    }
    /// Java next() reports an IllegalStateException on exhaustion. The
    /// native Iterator::next adapter instead returns None at that point.
    pub fn nextOrError(&mut self) -> PairResult<I::Item> {
        self.advance()?;
        self.records.pop_front().ok_or_else(SamPairError::empty)
    }
}
impl<I> SetMateInfoIterator<I>
where
    I: CloseableIterator,
    I::Item: BorrowMut<SAMRecord>,
{
    pub fn fromCloseable(source: I, setMateCigar: bool, ignoreMissingMates: bool) -> Self {
        Self::fromPeekable(
            PeekableIterator::fromCloseable(source),
            setMateCigar,
            ignoreMissingMates,
        )
    }
}
impl<I> Iterator for SetMateInfoIterator<I>
where
    I: Iterator,
    I::Item: BorrowMut<SAMRecord>,
{
    type Item = PairResult<I::Item>;
    fn next(&mut self) -> Option<Self::Item> {
        SetMateInfoIterator::hasNext(self).then(|| self.nextOrError())
    }
}
impl<I> CloseableIterator for SetMateInfoIterator<I>
where
    I: Iterator,
    I::Item: BorrowMut<SAMRecord>,
{
    fn hasNext(&mut self) -> bool {
        SetMateInfoIterator::hasNext(self)
    }
    fn close(&mut self) {
        SetMateInfoIterator::close(self)
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        SetMateInfoIterator::remove(self)
    }
}
