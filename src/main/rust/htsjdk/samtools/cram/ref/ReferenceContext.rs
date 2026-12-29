//! A nonnegative reference sequence identifier or one of the two CRAM
//! special contexts. UNINITIALIZED_REFERENCE_ID is not constructible.
#![allow(non_snake_case)]
use super::super::CRAMException;
use super::ReferenceContextType;
use java_behavior::hash_map::JavaKey;
use std::{cmp::Ordering, fmt};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ReferenceContext(i32);

impl ReferenceContext {
    pub const UNMAPPED_UNPLACED_ID: i32 = -1;
    pub const MULTIPLE_REFERENCE_ID: i32 = -2;
    pub const UNINITIALIZED_REFERENCE_ID: i32 = -3;
    pub const MULTIPLE_REFERENCE_CONTEXT: Self = Self(Self::MULTIPLE_REFERENCE_ID);
    pub const UNMAPPED_UNPLACED_CONTEXT: Self = Self(Self::UNMAPPED_UNPLACED_ID);
    pub fn new(id: i32) -> Result<Self, CRAMException> {
        if id < Self::MULTIPLE_REFERENCE_ID {
            Err(CRAMException::withMessage(format!(
                "Invalid reference sequence ID: {id}"
            )))
        } else {
            Ok(Self(id))
        }
    }
    pub const fn getType(self) -> ReferenceContextType {
        match self.0 {
            Self::MULTIPLE_REFERENCE_ID => ReferenceContextType::MULTIPLE_REFERENCE_TYPE,
            Self::UNMAPPED_UNPLACED_ID => ReferenceContextType::UNMAPPED_UNPLACED_TYPE,
            _ => ReferenceContextType::SINGLE_REFERENCE_TYPE,
        }
    }
    pub const fn getReferenceContextID(self) -> i32 {
        self.0
    }
    pub fn getReferenceSequenceID(self) -> Result<i32, CRAMException> {
        if self.isMappedSingleRef() {
            Ok(self.0)
        } else {
            Err(CRAMException::withMessage(format!(
                "This ReferenceContext does not have a valid reference sequence ID because its type is {}",
                self.getType()
            )))
        }
    }
    pub const fn isUnmappedUnplaced(self) -> bool {
        self.0 == Self::UNMAPPED_UNPLACED_ID
    }
    pub const fn isMultiRef(self) -> bool {
        self.0 == Self::MULTIPLE_REFERENCE_ID
    }
    pub const fn isMappedSingleRef(self) -> bool {
        self.0 >= 0
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    /// Combine the stable native reference type hash with the reference ID
    /// using HTSJDK's signed 32-bit arithmetic.
    pub const fn hashCode(&self) -> i32 {
        self.getType()
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(self.0)
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        self.0.cmp(&other.0) as i32
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl JavaKey for ReferenceContext {
    fn hash_code(&self) -> i32 {
        self.hashCode()
    }
    fn equals(&self, other: &Self) -> bool {
        self == other
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl fmt::Display for ReferenceContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Self::MULTIPLE_REFERENCE_ID => f.write_str("MULTIPLE_REFERENCE"),
            Self::UNMAPPED_UNPLACED_ID => f.write_str("UNMAPPED_UNPLACED"),
            id => write!(f, "SINGLE_REFERENCE: {id}"),
        }
    }
}
