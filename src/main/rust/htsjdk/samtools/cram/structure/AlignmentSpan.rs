//! Alignment coordinates and record counts for a single reference.
#![allow(non_snake_case)]
use super::AlignmentContext;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct AlignmentSpan {
    start: i32,
    span: i32,
    mapped: i32,
    unmapped: i32,
    unplaced: i32,
}
impl AlignmentSpan {
    pub const fn new(start: i32, span: i32, mapped: i32, unmapped: i32, unplaced: i32) -> Self {
        Self {
            start,
            span,
            mapped,
            unmapped,
            unplaced,
        }
    }
    pub const fn fromAlignmentContext(
        context: &AlignmentContext,
        mapped: i32,
        unmapped: i32,
        unplaced: i32,
    ) -> Self {
        Self::new(
            context.getAlignmentStart(),
            context.getAlignmentSpan(),
            mapped,
            unmapped,
            unplaced,
        )
    }
    pub fn combine(a: &Self, b: &Self) -> Self {
        let start = a.start.min(b.start);
        let span = if a.start == b.start {
            a.span.max(b.span)
        } else {
            a.start
                .wrapping_add(a.span)
                .max(b.start.wrapping_add(b.span))
                .wrapping_sub(start)
        };
        Self::new(
            start,
            span,
            a.mapped.wrapping_add(b.mapped),
            a.unmapped.wrapping_add(b.unmapped),
            a.unplaced.wrapping_add(b.unplaced),
        )
    }
    pub const fn getAlignmentStart(&self) -> i32 {
        self.start
    }
    pub const fn getAlignmentSpan(&self) -> i32 {
        self.span
    }
    pub const fn getMappedCount(&self) -> i32 {
        self.mapped
    }
    pub const fn getUnmappedCount(&self) -> i32 {
        self.unmapped
    }
    pub const fn getUnmappedUnplacedCount(&self) -> i32 {
        self.unplaced
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    pub fn hashCode(&self) -> i32 {
        [self.span, self.mapped, self.unmapped, self.unplaced]
            .into_iter()
            .fold(self.start, |n, v| n.wrapping_mul(31).wrapping_add(v))
    }
}
