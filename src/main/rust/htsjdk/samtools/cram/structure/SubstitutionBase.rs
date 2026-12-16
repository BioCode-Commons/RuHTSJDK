//! Declaration order determines both the serialized row order and how
//! equally frequent substitutions are ranked.
#![allow(non_snake_case)]
use super::data_series_type::structure_enum;

structure_enum!(
    SubstitutionBase,
    "htsjdk.samtools.cram.structure",
    A,
    C,
    G,
    T,
    N,
);
impl SubstitutionBase {
    pub const fn getBase(self) -> i8 {
        self.name().as_bytes()[0] as i8
    }
    pub(super) const fn index_of(symbol: i8) -> Option<usize> {
        match symbol as u8 {
            b'A' => Some(Self::A as usize),
            b'C' => Some(Self::C as usize),
            b'G' => Some(Self::G as usize),
            b'T' => Some(Self::T as usize),
            b'N' => Some(Self::N as usize),
            _ => None,
        }
    }
}
