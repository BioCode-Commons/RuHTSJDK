/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! HTSJDK one-based closed intervals. Coordinate equality ignores the name and strand.
#![allow(non_snake_case)]
use super::{CoordMath, Locatable};
use crate::htsjdk::tribble::{annotation::Strand, Feature, NamedFeature};
use java_behavior::hash_map::JavaKey;
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    sync::Arc,
};

#[derive(Clone, Debug)]
pub struct Interval {
    contig: Option<Arc<str>>,
    start: i32,
    end: i32,
    negative: bool,
    name: Option<Arc<str>>,
}

impl Interval {
    /// Java Interval(String, int, int). The implementation also permits end < start.
    pub fn new<'a>(contig: impl Into<Option<&'a str>>, start: i32, end: i32) -> Self {
        Self::withStrandAndName(contig, start, end, false, None)
    }
    /// Java Interval(Locatable) copies only the coordinate tuple.
    pub fn fromLocatable(loc: &dyn Locatable) -> Self {
        Self::new(loc.getContig(), loc.getStart(), loc.getEnd())
    }
    /// Java Interval(String, int, int, boolean, String).
    pub fn withStrandAndName<'a>(
        contig: impl Into<Option<&'a str>>,
        start: i32,
        end: i32,
        negative: bool,
        name: Option<&str>,
    ) -> Self {
        Self {
            contig: contig.into().map(Arc::from),
            start,
            end,
            negative,
            name: name.map(Arc::from),
        }
    }
    // Parsed records frequently use the dictionary's exact spelling. Aliases
    // must keep their original spelling even when they resolve to this record.
    pub(crate) fn from_reference(
        reference: &crate::htsjdk::samtools::SAMSequenceRecord,
        contig: Option<&str>,
        start: i32,
        end: i32,
        negative: bool,
        name: Option<&str>,
    ) -> Self {
        let contig = if contig == reference.getSequenceName() {
            reference.sharedSequenceName().cloned()
        } else {
            contig.map(Arc::from)
        };
        Self {
            contig,
            start,
            end,
            negative,
            name: name.map(Arc::from),
        }
    }
    pub fn getContig(&self) -> Option<&str> {
        self.contig.as_deref()
    }
    #[deprecated(note = "Use getContig")]
    pub fn getSequence(&self) -> Option<&str> {
        self.getContig()
    }
    pub fn getStart(&self) -> i32 {
        self.start
    }
    pub fn getEnd(&self) -> i32 {
        self.end
    }
    pub(super) fn extend_end(&mut self, end: i32) {
        self.end = self.end.max(end);
    }
    pub fn getName(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn isNegativeStrand(&self) -> bool {
        self.negative
    }
    pub fn isPositiveStrand(&self) -> bool {
        !self.negative
    }
    pub fn getStrand(&self) -> Strand {
        if self.negative {
            Strand::NEGATIVE
        } else {
            Strand::FORWARD
        }
    }
    // Unlike Locatable.overlaps, Interval.intersects calls equals on the left contig.
    fn same_contig(&self, other: &Self) -> Result<bool, &'static str> {
        let left=self.getContig().ok_or("Cannot invoke \"String.equals(Object)\" because the return value of \"htsjdk.samtools.util.Interval.getContig()\" is null")?;
        Ok(Some(left) == other.getContig())
    }
    pub fn intersects(&self, other: &Self) -> Result<bool, &'static str> {
        Ok(self.same_contig(other)?
            && CoordMath::overlaps(self.start, self.end, other.start, other.end))
    }
    pub fn getIntersectionLength(&self, other: &Self) -> Result<i32, &'static str> {
        Ok(if self.intersects(other)? {
            CoordMath::getOverlap(self.start, self.end, other.start, other.end)
        } else {
            0
        })
    }
    pub fn intersect(&self, other: &Self) -> Result<Self, String> {
        if !self.intersects(other)? {
            return Err(format!("{other} does not intersect {self}"));
        }
        let label = format!(
            "{} intersection {}",
            self.getName().unwrap_or("null"),
            other.getName().unwrap_or("null")
        );
        Ok(Self {
            start: self.start.max(other.start),
            end: self.end.min(other.end),
            name: Some(Arc::from(label)),
            ..self.clone()
        })
    }
    pub fn abuts(&self, other: &Self) -> Result<bool, &'static str> {
        Ok(self.same_contig(other)?
            && (self.start == other.end.wrapping_add(1) || other.start == self.end.wrapping_add(1)))
    }
    pub fn length(&self) -> i32 {
        CoordMath::getLength(self.start, self.end)
    }
    pub fn pad(&self, left: i32, right: i32) -> Self {
        Self {
            start: self.start.wrapping_sub(left),
            end: self.end.wrapping_add(right),
            ..self.clone()
        }
    }
    pub fn countBases<'a>(intervals: impl IntoIterator<Item = &'a Self>) -> i64 {
        intervals.into_iter().fold(0_i64, |total, it| {
            total.wrapping_add(i64::from(it.length()))
        })
    }
    /// Java string comparison returns a signed difference between UTF-16 units.
    pub fn compareTo<'a>(&self, other: impl Into<Option<&'a Self>>) -> Result<i32, &'static str> {
        let Some(other) = other.into() else {
            return Ok(-1);
        };
        let left=self.getContig().ok_or("Cannot invoke \"String.compareTo(String)\" because the return value of \"htsjdk.samtools.util.Interval.getContig()\" is null")?;
        let right = other
            .getContig()
            .ok_or("Cannot read field \"value\" because \"anotherString\" is null")?;
        if left != right {
            for (a, b) in left.encode_utf16().zip(right.encode_utf16()) {
                if a != b {
                    return Ok(i32::from(a) - i32::from(b));
                }
            }
            return Ok((left.encode_utf16().count() as i32)
                .wrapping_sub(right.encode_utf16().count() as i32));
        }
        Ok(if self.start == other.start {
            self.end.wrapping_sub(other.end)
        } else {
            self.start.wrapping_sub(other.start)
        })
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> Result<bool, &'static str> {
        let Some(other) = other.into() else {
            return Ok(false);
        };
        Ok(std::ptr::eq(self, other) || self.compareTo(other)? == 0)
    }
    /// Preserve the upstream null-name failure after coordinates and strand have matched.
    pub fn equalsWithStrandAndName<'a>(
        &self,
        other: impl Into<Option<&'a Self>>,
    ) -> Result<bool, &'static str> {
        let Some(other) = other.into() else {
            return Ok(false);
        };
        if !self.equals(other)? || self.negative != other.negative {
            return Ok(false);
        }
        let name = self
            .getName()
            .ok_or("Cannot invoke \"String.equals(Object)\" because \"this.name\" is null")?;
        Ok(Some(name) == other.getName())
    }
    pub fn hashCode(&self) -> Result<i32, &'static str> {
        let name=self.getContig().ok_or("Cannot invoke \"String.hashCode()\" because the return value of \"htsjdk.samtools.util.Interval.getContig()\" is null")?;
        Ok(name
            .encode_utf16()
            .map(i32::from)
            .chain([self.start, self.end])
            .fold(0_i32, |h, x| h.wrapping_mul(31).wrapping_add(x)))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl Locatable for Interval {
    fn getContig(&self) -> Option<&str> {
        self.contig.as_deref()
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
impl Feature for Interval {}
impl NamedFeature for Interval {
    fn getName(&self) -> Option<&str> {
        self.name.as_deref()
    }
}
impl PartialEq for Interval {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.end == other.end && self.contig == other.contig
    }
}
impl Eq for Interval {}
impl JavaKey for Interval {
    fn hash_code(&self) -> i32 {
        // An interval without a contig has no hash code in Java.
        self.hashCode().unwrap_or_default()
    }
    fn equals(&self, other: &Self) -> bool {
        self == other
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        self.compareTo(other).ok().map(|order| order.cmp(&0))
    }
}
impl Hash for Interval {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.contig, self.start, self.end).hash(state)
    }
}
impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}-{}\t{}\t{}",
            self.getContig().unwrap_or("null"),
            self.start,
            self.end,
            self.getStrand(),
            self.getName().unwrap_or(".")
        )
    }
}
