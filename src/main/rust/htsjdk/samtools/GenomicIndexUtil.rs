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

//! HTSJDK 5.0.0 binning calculations for BAM and Tribble indices.
#![allow(non_snake_case)]

use std::ops::Range;

/// The set bits returned by Java's `regionToBins`, stored as disjoint ranges.
/// Even a query spanning a whole reference only needs one range per level.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CandidateBins {
    ranges: Vec<Range<i32>>,
}

impl CandidateBins {
    /// Construct a set for an arbitrary bin selection. Each selected bin and
    /// its exclusive upper bound must fit in a nonnegative Java `int`.
    pub fn fromBinNumbers(numbers: impl IntoIterator<Item = i32>) -> Result<Self, String> {
        let mut bins: Vec<_> = numbers.into_iter().collect();
        bins.sort_unstable();
        bins.dedup();
        let mut ranges: Vec<Range<i32>> = Vec::new();
        for bin in bins {
            if bin < 0 {
                return Err(format!("bitIndex < 0: {bin}"));
            }
            let end = bin
                .checked_add(1)
                .ok_or_else(|| format!("Bin range overflow: {bin}"))?;
            if let Some(last) = ranges.last_mut() {
                if last.end == bin {
                    last.end = end;
                    continue;
                }
            }
            ranges.push(bin..end);
        }
        Ok(Self { ranges })
    }

    /// Enumerate the set bits in increasing bin order.
    pub fn iter(&self) -> impl Iterator<Item = i32> + '_ {
        self.ranges.iter().cloned().flatten()
    }

    pub fn cardinality(&self) -> i32 {
        self.ranges
            .iter()
            .map(|range| range.end - range.start)
            .sum()
    }

    /// Index immediately after the highest set bit.
    pub fn length(&self) -> i32 {
        self.ranges.last().map_or(0, |range| range.end)
    }

    pub fn isEmpty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn get(&self, bin: i32) -> Result<bool, String> {
        if bin < 0 {
            return Err(format!("bitIndex < 0: {bin}"));
        }
        Ok(self.ranges.iter().any(|range| range.contains(&bin)))
    }

    /// Return the first set bit at or after the given index, or -1 if none.
    pub fn nextSetBit(&self, from: i32) -> Result<i32, String> {
        if from < 0 {
            return Err(format!("fromIndex < 0: {from}"));
        }
        Ok(self
            .ranges
            .iter()
            .find(|range| range.end > from)
            .map_or(-1, |range| range.start.max(from)))
    }
}

#[derive(Debug, Default)]
pub struct GenomicIndexUtil;

impl GenomicIndexUtil {
    pub const BIN_GENOMIC_SPAN: i32 = 512 * 1024 * 1024;
    pub const LEVEL_STARTS: [i32; 6] = [0, 1, 9, 73, 585, 4681];
    pub const MAX_BINS: i32 = 37450;
    pub const MAX_LINEAR_INDEX_SIZE: i32 = Self::MAX_BINS + 1 - Self::LEVEL_STARTS[5];
    pub const UNSET_GENOMIC_LOCATION: i32 = 0;

    /// The implicit public `GenomicIndexUtil()` constructor.
    pub const fn new() -> Self {
        Self
    }

    /// BAI/TBI level. The lowercase `l` matches the Java method name.
    pub fn binTolevel(bin: i32) -> Result<i32, String> {
        if !(0..=Self::MAX_BINS).contains(&bin) {
            return Err("Bin number must be >=0 and <= 37450".into());
        }
        Ok(((7 * bin + 1).ilog2() / 3) as i32)
    }

    /// Number of reference bases per BAI/TBI bin at this level.
    pub fn levelToSize(level: i32) -> Result<i32, String> {
        if !(0..=5).contains(&level) {
            return Err("Level number must be >=0 and <= 5".into());
        }
        Ok(1 << (29 - 3 * level))
    }

    /// Diagnostic text with the comma grouping of HTSJDK's US locale formatter.
    pub fn getBinSummaryString(bin: i32) -> Result<String, String> {
        fn grouped(value: i32) -> String {
            let mut digits = value.to_string();
            let mut end = digits.len();
            while end > 3 {
                end -= 3;
                digits.insert(end, ',');
            }
            digits
        }
        let level = Self::binTolevel(bin)?;
        let first = *Self::LEVEL_STARTS.get(level as usize).ok_or_else(|| {
            format!(
                "Index {level} out of bounds for length {}",
                Self::LEVEL_STARTS.len()
            )
        })?;
        let size = Self::levelToSize(level)?;
        let start = (bin - first) * size;
        Ok(format!(
            "bin={bin}, level={level}, first bin={first}, bin size={} bin range=({}-{})",
            grouped(size),
            grouped(start),
            grouped(start + size)
        ))
    }

    /// Java `regionToBin(int, int)` takes the zero-based half-open range `[beg, end)`.
    pub fn regionToBin(beg: i32, end: i32) -> i32 {
        Self::regionToBinWithParameters(beg, end, 14, 6)
    }

    /// Java `regionToBin(int, int, int, int)` with a configurable smallest
    /// bin width of 2^minShift and a depth that includes the root.
    pub fn regionToBinWithParameters(beg: i32, end: i32, minShift: i32, binDepth: i32) -> i32 {
        let max_shift = minShift.wrapping_add(binDepth.wrapping_sub(1).wrapping_mul(3));
        let mut width = minShift;
        let last = end.wrapping_sub(1);
        // Java int shifts repeat after 32 steps, even with an oversized depth.
        for _ in 0..32 {
            if width >= max_shift {
                break;
            }
            let index = beg.wrapping_shr(width as u32);
            if index == last.wrapping_shr(width as u32) {
                let first = 1i32
                    .wrapping_shl(max_shift.wrapping_sub(width) as u32)
                    .wrapping_sub(1)
                    / 7;
                return first.wrapping_add(index);
            }
            width = width.wrapping_add(3);
        }
        0
    }

    /// Java `regionToBins(int, int)` uses one-based, inclusive query coordinates.
    /// Nonpositive coordinates select the corresponding boundary of the reference.
    /// A reversed range after masking maps to `None`.
    pub fn regionToBins(startPos: i32, endPos: i32) -> Option<CandidateBins> {
        Self::regionToBinsWithParameters(startPos, endPos, 14, 6)
            .expect("BAI bin indices always fit in a nonnegative Java int")
    }

    /// Java `regionToBins(int, int, int, int)`. Preserve Java's 64-bit position
    /// mask and checked bit ranges, including the cast to 32-bit bin numbers.
    pub fn regionToBinsWithParameters(
        startPos: i32,
        endPos: i32,
        minShift: i32,
        binDepth: i32,
    ) -> Result<Option<CandidateBins>, String> {
        let max_shift = minShift.wrapping_add(binDepth.wrapping_sub(1).wrapping_mul(3));
        let max_pos = 1i64.wrapping_shl(max_shift as u32).wrapping_sub(1);
        let start = if startPos <= 0 {
            0
        } else {
            (i64::from(startPos) - 1) & max_pos
        };
        let end = if endPos <= 0 {
            max_pos
        } else {
            (i64::from(endPos) - 1) & max_pos
        };
        if start > end {
            return Ok(None);
        }

        let mut ranges = Vec::with_capacity(binDepth.clamp(1, 8) as usize);
        ranges.push(0..1);
        let mut first = 1i32;
        let mut width = max_shift.wrapping_sub(3);
        for level in 1..binDepth {
            let from = (start.wrapping_shr(width as u32) as i32).wrapping_add(first);
            let to = (end.wrapping_shr(width as u32) as i32)
                .wrapping_add(first)
                .wrapping_add(1);
            if from < 0 {
                return Err(format!("fromIndex < 0: {from}"));
            }
            if to < 0 {
                return Err(format!("toIndex < 0: {to}"));
            }
            if from > to {
                return Err(format!("fromIndex: {from} > toIndex: {to}"));
            }
            if from < to {
                ranges.push(from..to);
            }
            first = first.wrapping_add(1i32.wrapping_shl(level.wrapping_mul(3) as u32));
            width = width.wrapping_sub(3);
        }
        // Nonstandard shifts can map multiple levels onto the same bits.
        ranges.sort_unstable_by_key(|range| range.start);
        ranges.dedup_by(|current, previous| {
            if current.start <= previous.end {
                previous.end = previous.end.max(current.end);
                true
            } else {
                false
            }
        });
        Ok(Some(CandidateBins { ranges }))
    }
}
