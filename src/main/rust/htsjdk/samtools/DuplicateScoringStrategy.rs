/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! Duplicate scores and deterministic tie breaking for SAM alignments.
#![allow(non_snake_case)]

use super::{
    util::{JavaComparable, Murmur3},
    Cigar, SAMRecord, SAMRecordError, SAMTag, TextCigarCodec,
};
use std::{borrow::Cow, fmt};

#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScoringStrategy {
    SUM_OF_BASE_QUALITIES,
    TOTAL_MAPPED_REFERENCE_LENGTH,
    RANDOM,
}
impl ScoringStrategy {
    pub const fn values() -> &'static [Self] {
        &[
            Self::SUM_OF_BASE_QUALITIES,
            Self::TOTAL_MAPPED_REFERENCE_LENGTH,
            Self::RANDOM,
        ]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::SUM_OF_BASE_QUALITIES => "SUM_OF_BASE_QUALITIES",
            Self::TOTAL_MAPPED_REFERENCE_LENGTH => "TOTAL_MAPPED_REFERENCE_LENGTH",
            Self::RANDOM => "RANDOM",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().iter().copied().find(|v|v.name()==name)
            .ok_or_else(||format!("No enum constant htsjdk.samtools.DuplicateScoringStrategy.ScoringStrategy.{name}"))
    }
}
impl fmt::Display for ScoringStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

type ScoreResult<T> = Result<T, SAMRecordError>;

#[derive(Debug, Default, Clone, Copy)]
pub struct DuplicateScoringStrategy;

impl DuplicateScoringStrategy {
    pub const fn new() -> Self {
        Self
    }

    pub(super) fn mateCigar(record: &SAMRecord) -> ScoreResult<Option<Cigar>> {
        record
            .getStringAttribute(SAMTag::MC)?
            .map(|text| {
                TextCigarCodec::decode(text).map_err(|msg| {
                    if msg.starts_with("Index ") {
                        SAMRecordError::Index(msg)
                    } else {
                        SAMRecordError::IllegalArgument(msg)
                    }
                })
            })
            .transpose()
    }

    pub fn computeDuplicateScore(
        record: &SAMRecord,
        strategy: ScoringStrategy,
    ) -> ScoreResult<i16> {
        Self::computeDuplicateScoreWithMate(record, strategy, false)
    }

    /// The first score on a record is cached, independently of strategy and
    /// assumeMateCigar. To rescore a record from scratch use its deep copy.
    pub fn computeDuplicateScoreWithMate(
        record: &SAMRecord,
        strategy: ScoringStrategy,
        assumeMateCigar: bool,
    ) -> ScoreResult<i16> {
        Self::score(record, strategy, assumeMateCigar, true)
    }

    /// For a single-use reader record that will be discarded immediately
    /// after constructing a read end. Respect an existing cached score but
    /// do not allocate or populate a transient map for this call.
    pub fn score_for_read_end(record: &SAMRecord, strategy: ScoringStrategy) -> ScoreResult<i16> {
        Self::score(record, strategy, false, false)
    }

    pub(super) fn sum_quality_score(qualities: &[u8]) -> i16 {
        // Preserve the signed-byte comparison and integer narrowing in Java.
        qualities
            .iter()
            .fold(0_i32, |sum, &q| {
                if q as i8 >= 15 {
                    sum.wrapping_add(i32::from(q))
                } else {
                    sum
                }
            })
            .min(i32::from(i16::MAX / 2)) as i16
    }

    fn score(
        record: &SAMRecord,
        strategy: ScoringStrategy,
        assumeMateCigar: bool,
        cache: bool,
    ) -> ScoreResult<i16> {
        if let Some(cached) = record.duplicate_score() {
            return Ok(cached);
        }
        fn capped(value: i32) -> i16 {
            value.min(i32::from(i16::MAX / 2)) as i16
        }
        let mut score = match strategy {
            ScoringStrategy::SUM_OF_BASE_QUALITIES => {
                // Never expose the retained bytes. Missing, exceptional or
                // previously accessed qualities use the normal getter.
                let pending = if cache {
                    None
                } else {
                    record.pending_sequence_bytes().map(|(_, q)| q)
                };
                let qualities = match pending {
                    Some(qualities) => qualities,
                    None => record.tryGetBaseQualities()?.ok_or_else(|| {
                        SAMRecordError::NullPointer(
                            "Cannot read the array length because \"<local2>\" is null".into(),
                        )
                    })?,
                };
                Self::sum_quality_score(qualities)
            }
            ScoringStrategy::TOTAL_MAPPED_REFERENCE_LENGTH => {
                let mut length = if record.getReadUnmappedFlag() {
                    0
                } else {
                    let cigar=record.getCigarOrNull()?.ok_or_else(||SAMRecordError::NullPointer(
                        "Cannot invoke \"htsjdk.samtools.Cigar.getReferenceLength()\" because the return value of \"htsjdk.samtools.SAMRecord.getCigar()\" is null".into()))?;
                    capped(cigar.getReferenceLength())
                };
                if assumeMateCigar && record.getReadPairedFlag() && !record.getMateUnmappedFlag()? {
                    let cigar=Self::mateCigar(record)?.ok_or_else(||SAMRecordError::NullPointer(
                        "Cannot invoke \"htsjdk.samtools.Cigar.getReferenceLength()\" because the return value of \"htsjdk.samtools.SAMUtils.getMateCigar(htsjdk.samtools.SAMRecord)\" is null".into()))?;
                    length = length.wrapping_add(capped(cigar.getReferenceLength()));
                }
                length
            }
            ScoringStrategy::RANDOM => {
                let name=record.tryGetReadName()?.ok_or_else(||SAMRecordError::NullPointer(
                    "Cannot invoke \"java.lang.CharSequence.length()\" because \"input\" is null".into()))?;
                let hash = Murmur3::new(1).hashUnencodedChars(name);
                ((hash & 0x3fff) as i16).wrapping_sub(i16::MIN / 4)
            }
        };
        if record.getReadFailsVendorQualityCheckFlag() {
            score = score.wrapping_add(i16::MIN / 2);
        }
        if cache {
            record.set_duplicate_score(score);
        }
        Ok(score)
    }

    pub fn compare(a: &SAMRecord, b: &SAMRecord, strategy: ScoringStrategy) -> ScoreResult<i32> {
        Self::compareWithMate(a, b, strategy, false)
    }

    pub fn compareWithMate(
        a: &SAMRecord,
        b: &SAMRecord,
        strategy: ScoringStrategy,
        assumeMateCigar: bool,
    ) -> ScoreResult<i32> {
        if a.getReadPairedFlag() != b.getReadPairedFlag() {
            return Ok(if a.getReadPairedFlag() { -1 } else { 1 });
        }
        let right = Self::computeDuplicateScoreWithMate(b, strategy, assumeMateCigar)?;
        let left = Self::computeDuplicateScoreWithMate(a, strategy, assumeMateCigar)?;
        let cmp = i32::from(right) - i32::from(left);
        if cmp != 0 {
            return Ok(cmp);
        }
        // The implementation resolves ties by RG and read name, without MAPQ.
        let lhs = canonical_name(a)?;
        let rhs = canonical_name(b)?;
        let lhs=lhs.ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"String.compareTo(String)\" because the return value of \"htsjdk.samtools.SAMUtils.getCanonicalRecordName(htsjdk.samtools.SAMRecord)\" is null".into()))?;
        let rhs = rhs.ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot read field \"value\" because \"anotherString\" is null".into(),
            )
        })?;
        Ok(lhs.as_ref().javaCompareTo(rhs.as_ref()))
    }
}

fn canonical_name(record: &SAMRecord) -> ScoreResult<Option<Cow<'_, str>>> {
    Ok(match record.getStringAttribute(SAMTag::RG)? {
        Some(group) => Some(Cow::Owned(format!(
            "{group}:{}",
            record.tryGetReadName()?.unwrap_or("null")
        ))),
        None => record.tryGetReadName()?.map(Cow::Borrowed),
    })
}
