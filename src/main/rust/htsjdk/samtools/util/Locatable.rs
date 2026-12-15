//! The `htsjdk.samtools.util.Locatable` interface from HTSJDK 5.0.0.
//! A missing contig or a null Java argument maps to `None`.
#![allow(non_snake_case)]

use super::CoordMath;

/// A single genomic interval with one-based, inclusive coordinates.
/// Positions are undefined when the contig is absent.
pub trait Locatable {
    /// Contig name, or `None` when there is no unique mapping.
    fn getContig(&self) -> Option<&str>;

    /// Inclusive first position.
    fn getStart(&self) -> i32;

    /// Inclusive last position.
    fn getEnd(&self) -> i32;

    /// Number of reference positions covered.
    fn getLengthOnReference(&self) -> i32 {
        CoordMath::getLength(self.getStart(), self.getEnd())
    }

    /// Whether this interval overlaps the other on the same contig.
    fn overlaps(&self, other: Option<&dyn Locatable>) -> bool {
        self.withinDistanceOf(other, 0)
    }

    /// Expand both ends of the other interval by the signed distance and test overlap.
    fn withinDistanceOf(&self, other: Option<&dyn Locatable>, distance: i32) -> bool {
        self.contigsMatch(other)
            && other.is_some_and(|other| {
                CoordMath::overlaps(
                    self.getStart(),
                    self.getEnd(),
                    other.getStart().wrapping_sub(distance),
                    other.getEnd().wrapping_add(distance),
                )
            })
    }

    /// Whether this interval covers the entire other interval on the same contig.
    fn contains(&self, other: Option<&dyn Locatable>) -> bool {
        self.contigsMatch(other)
            && other.is_some_and(|other| {
                CoordMath::encloses(
                    self.getStart(),
                    self.getEnd(),
                    other.getStart(),
                    other.getEnd(),
                )
            })
    }

    /// Match contigs by exact name. Two missing contigs do not match.
    fn contigsMatch(&self, other: Option<&dyn Locatable>) -> bool {
        self.getContig().is_some()
            && other.is_some_and(|other| self.getContig() == other.getContig())
    }
}
