//! HTSJDK 5.0.0 virtual file pointer interval with an exclusive end.
#![allow(non_snake_case)]

use super::{util::BlockCompressedFilePointerUtil as Pointer, BAMIndexError};
use java_behavior::object_sort::{sort_order, SortFailure};
use std::{borrow::Borrow, convert::Infallible, fmt};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Chunk {
    start: i64,
    end: i64,
}

impl Chunk {
    pub const fn new(start: i64, end: i64) -> Self {
        Self { start, end }
    }
    pub const fn getChunkStart(&self) -> i64 {
        self.start
    }
    pub const fn getChunkEnd(&self) -> i64 {
        self.end
    }
    pub fn setChunkStart(&mut self, value: i64) {
        self.start = value
    }
    pub fn setChunkEnd(&mut self, value: i64) {
        self.end = value
    }

    /// HTSJDK compares the sign of the difference, including Java long wraparound.
    pub fn compareTo(&self, other: &Self) -> i32 {
        let a = self.start.wrapping_sub(other.start);
        if a != 0 {
            a.signum() as i32
        } else {
            self.end.wrapping_sub(other.end).signum() as i32
        }
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    /// Equal ranges overlap, including two identical zero-length chunks.
    pub fn overlaps(&self, other: &Self) -> bool {
        match self.compareTo(other) {
            0 => true,
            -1 => Pointer::compare(self.end, other.start) > 0,
            _ => Pointer::compare(other.end, self.start) > 0,
        }
    }

    /// Equality of packed endpoints compares both the address and its offset.
    pub const fn isAdjacentTo(&self, other: &Self) -> bool {
        self.end == other.start || self.start == other.end
    }

    pub fn shift(&self, offset: i64) -> Result<Self, String> {
        Ok(Self::new(
            Pointer::shift(self.start, offset)?,
            Pointer::shift(self.end, offset)?,
        ))
    }

    pub fn hashCode(&self) -> i32 {
        let hash = |v: i64| (v ^ (v >> 32)) as i32;
        hash(self.start)
            .wrapping_mul(31)
            .wrapping_add(hash(self.end))
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    /// Sort the supplied slice in place, skip chunks ending at or before the
    /// minimum, and update the end of the first chunk of every merged run.
    /// The returned vector owns a snapshot of the surviving ranges.
    pub fn optimizeChunkList(
        chunks: &mut [Self],
        minimum_offset: i64,
    ) -> Result<Vec<Self>, BAMIndexError> {
        let order = Self::sorted_order(chunks)?;
        let sorted = Vec::from_iter(order.into_iter().map(|index| chunks[index]));
        chunks.copy_from_slice(&sorted);
        Ok(Self::coalesce(chunks.iter_mut(), minimum_offset))
    }

    /// The order in which Java sorts the chunks. The offsets of a damaged index can lie so far
    /// apart that their differences overflow. Then the comparisons contradict each other, and
    /// the sort of Java leaves an order of its own or fails.
    pub(crate) fn sorted_order(chunks: &[impl Borrow<Self>]) -> Result<Vec<usize>, BAMIndexError> {
        let compare = |a: usize, b: usize| {
            Ok::<_, Infallible>(chunks[a].borrow().compareTo(chunks[b].borrow()))
        };
        let (order, result) = sort_order(chunks.len(), compare);
        match result {
            Ok(()) => Ok(order),
            Err(SortFailure::IllegalArgument(message)) => {
                Err(BAMIndexError::IllegalArgument(message.into()))
            }
            Err(SortFailure::Comparison(never)) => match never {},
        }
    }

    /// Accept sorted mutable references so a span merge can also extend the
    /// original chunks while leaving each input span's list order intact.
    pub(super) fn coalesce<'a>(
        chunks: impl Iterator<Item = &'a mut Self>,
        minimum_offset: i64,
    ) -> Vec<Self> {
        let mut result = Vec::new();
        let mut previous: Option<&mut Self> = None;
        for chunk in chunks {
            if chunk.end <= minimum_offset {
                continue;
            }
            if let Some(last) = previous.as_deref_mut() {
                if last.overlaps(chunk) || last.isAdjacentTo(chunk) {
                    last.end = last.end.max(chunk.end);
                    continue;
                }
                result.push(*last);
            }
            previous = Some(chunk);
        }
        if let Some(last) = previous {
            result.push(*last);
        }
        result
    }
}

impl fmt::Display for Chunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The reference formatter uses signed right shifts, even for sentinels.
        write!(
            f,
            "{}:{}-{}:{}",
            self.start >> 16,
            self.start & 0xffff,
            self.end >> 16,
            self.end & 0xffff
        )
    }
}
