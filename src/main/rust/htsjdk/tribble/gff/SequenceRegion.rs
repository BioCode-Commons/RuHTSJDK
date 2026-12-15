//! A declared GFF3 sequence region. Circular regions admit features that
//! extend beyond one end if part of the feature lies inside the region.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::util::{Locatable, TupleElement};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SequenceRegion {
    contig: String,
    start: i32,
    end: i32,
    circular: bool,
}
impl SequenceRegion {
    pub fn new(contig: impl Into<String>, start: i32, end: i32) -> Self {
        Self::withCircular(contig, start, end, false)
    }
    pub fn withCircular(contig: impl Into<String>, start: i32, end: i32, circular: bool) -> Self {
        Self {
            contig: contig.into(),
            start,
            end,
            circular,
        }
    }
    pub fn setCircular(&mut self, circular: bool) {
        self.circular = circular;
    }
    pub fn markCircular(&mut self) {
        self.setCircular(true);
    }
    pub fn isCircular(&self) -> bool {
        self.circular
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        Some(self) == other.into()
    }
    pub fn hashCode(&self) -> i32 {
        [self.start, self.end, self.circular.javaHashCode()]
            .into_iter()
            .fold(self.contig.javaHashCode(), |h, v| {
                h.wrapping_mul(31).wrapping_add(v)
            })
    }
}
impl Locatable for SequenceRegion {
    fn getContig(&self) -> Option<&str> {
        Some(&self.contig)
    }
    fn getStart(&self) -> i32 {
        self.start
    }
    fn getEnd(&self) -> i32 {
        self.end
    }
}
