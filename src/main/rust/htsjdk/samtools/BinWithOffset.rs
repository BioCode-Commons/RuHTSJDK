//! HTSJDK 5.0.0 CSI bin carrying the offset of its first overlapping record.
#![allow(non_snake_case)]

use super::Bin;
use std::hash::{Hash, Hasher};
use std::ops::{Deref, DerefMut};

#[derive(Clone, Debug)]
pub struct BinWithOffset {
    bin: Bin,
    offset: i64,
}

impl BinWithOffset {
    pub const fn new(reference_sequence: i32, bin_number: i32, offset: i64) -> Self {
        Self {
            bin: Bin::new(reference_sequence, bin_number),
            offset,
        }
    }
    /// Preserve the spelling of the Java CSI accessor.
    pub const fn getlOffset(&self) -> i64 {
        self.offset
    }
}

impl Deref for BinWithOffset {
    type Target = Bin;
    fn deref(&self) -> &Bin {
        &self.bin
    }
}
impl DerefMut for BinWithOffset {
    fn deref_mut(&mut self) -> &mut Bin {
        &mut self.bin
    }
}

/// Like the inherited Java equality, ignore the CSI offset.
impl PartialEq for BinWithOffset {
    fn eq(&self, other: &Self) -> bool {
        self.bin == other.bin
    }
}
impl Eq for BinWithOffset {}
impl Hash for BinWithOffset {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bin.hash(state);
    }
}
