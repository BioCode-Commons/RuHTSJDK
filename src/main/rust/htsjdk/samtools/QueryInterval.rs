//! HTSJDK 5.0.0 reference-relative BAM query intervals.
#![allow(non_snake_case)]

use super::util::CoordMath;
use java_behavior::object_sort::{sort_by, CONTRACT_VIOLATED};
use std::convert::Infallible;
use std::fmt;

/// `Arrays.sort` with a comparator that keeps its contract if no item is `suspect`. Otherwise the
/// order, and whether Java refuses the items, depends on the steps of its sort.
pub(crate) fn sort_intervals<T: Clone>(
    items: &mut [T],
    suspect: impl Fn(&T) -> bool,
    compare: impl Fn(&T, &T) -> i32,
) -> Result<(), String> {
    if items.iter().any(suspect) {
        return sort_by(items, |a, b| Ok::<_, Infallible>(compare(a, b)))
            .map_err(|_| CONTRACT_VIOLATED.to_owned());
    }
    items.sort_by(|a, b| compare(a, b).cmp(&0));
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct QueryInterval {
    /// Index in the sequence dictionary of the file being queried.
    pub referenceIndex: i32,
    /// One-based inclusive start.
    pub start: i32,
    /// One-based inclusive end. HTSJDK treats exactly zero as open-ended in
    /// comparison, overlap detection and merging.
    pub end: i32,
}

impl QueryInterval {
    /// Java `QueryInterval(int referenceIndex, int start, int end)`.
    pub fn new(referenceIndex: i32, start: i32, end: i32) -> Result<Self, String> {
        if referenceIndex < 0 {
            return Err(format!("Invalid reference index {referenceIndex}"));
        }
        Ok(Self {
            referenceIndex,
            start,
            end,
        })
    }

    /// Compare by reference, then start, then end. An open end sorts last.
    /// Preserve the full signed difference returned by the Java comparator.
    pub fn compareTo(&self, other: &Self) -> i32 {
        if self.referenceIndex != other.referenceIndex {
            self.referenceIndex.wrapping_sub(other.referenceIndex)
        } else if self.start != other.start {
            self.start.wrapping_sub(other.start)
        } else if self.end == other.end {
            0
        } else if self.end == 0 {
            1
        } else if other.end == 0 {
            -1
        } else {
            self.end.wrapping_sub(other.end)
        }
    }

    pub fn endsAtStartOf(&self, other: &Self) -> bool {
        self.referenceIndex == other.referenceIndex && self.end.wrapping_add(1) == other.start
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        let inclusive_end = |end| if end == 0 { i32::MAX } else { end };
        self.referenceIndex == other.referenceIndex
            && CoordMath::overlaps(
                self.start,
                inclusive_end(self.end),
                other.start,
                inclusive_end(other.end),
            )
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    /// Sort the caller's intervals in place and return a separate list merging
    /// adjacent or overlapping intervals on the same reference. The differences of the
    /// comparison can overflow if a field is negative, and Java may then refuse the intervals.
    pub fn optimizeIntervals(input: &mut [Self]) -> Result<Vec<Self>, String> {
        let suspect = |i: &Self| i.referenceIndex.min(i.start).min(i.end) < 0;
        sort_intervals(input, suspect, Self::compareTo)?;
        let Some((&first, rest)) = input.split_first() else {
            return Ok(Vec::new());
        };
        let mut previous = first;
        let mut unique = Vec::new();
        for &next in rest {
            if previous.endsAtStartOf(&next) || previous.overlaps(&next) {
                previous.end = if previous.end == 0 || next.end == 0 {
                    0
                } else {
                    previous.end.max(next.end)
                };
            } else {
                unique.push(previous);
                previous = next;
            }
        }
        unique.push(previous);
        Ok(unique)
    }

    /// Report the first out-of-order, overlapping or adjacent pair.
    pub fn assertIntervalsOptimized(intervals: &[Self]) -> Result<(), String> {
        for pair in intervals.windows(2) {
            let (previous, current) = (&pair[0], &pair[1]);
            if previous.compareTo(current) >= 0 {
                return Err(format!(
                    "List of intervals is not sorted: {previous} >= {current}"
                ));
            }
            if previous.overlaps(current) {
                return Err(format!(
                    "List of intervals is not optimized: {previous} intersects {current}"
                ));
            }
            if previous.endsAtStartOf(current) {
                return Err(format!(
                    "List of intervals is not optimized: {previous} abuts {current}"
                ));
            }
        }
        Ok(())
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> i32 {
        self.referenceIndex
            .wrapping_mul(31)
            .wrapping_add(self.start)
            .wrapping_mul(31)
            .wrapping_add(self.end)
    }
}

impl fmt::Display for QueryInterval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}-{}", self.referenceIndex, self.start, self.end)
    }
}
