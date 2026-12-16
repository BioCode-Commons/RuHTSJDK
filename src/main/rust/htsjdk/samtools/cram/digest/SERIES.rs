//! Record byte series used to compute CRAM content digests.
#![allow(non_snake_case, clippy::upper_case_acronyms)]
use crate::htsjdk::samtools::{
    cram::structure::CRAMCompressionRecord, SAMRecord, SAMRecordBufferMut,
};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum SERIES {
    BASES,
    SCORES,
}

impl SERIES {
    pub const fn values() -> &'static [Self] {
        &[Self::BASES, Self::SCORES]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::BASES => "BASES",
            Self::SCORES => "SCORES",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|s| s.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.cram.digest.SERIES.{name}"))
    }
    pub fn valueOfNullable(name: Option<&str>) -> Result<Self, String> {
        Self::valueOf(name.ok_or("Name is null")?)
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn compareTo(&self, other: &Self) -> i32 {
        self.ordinal() - other.ordinal()
    }
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into() == Some(self)
    }
    /// Stable local identity in place of JVM-specific enum hashes.
    pub const fn hashCode(self) -> i32 {
        self.ordinal() + 1
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }

    pub fn getBytes(self, record: &SAMRecord) -> Option<&[u8]> {
        match self {
            Self::BASES => record.getReadBases(),
            Self::SCORES => record.getBaseQualities(),
        }
    }
    pub fn getBytesMut(self, record: &mut SAMRecord) -> Option<SAMRecordBufferMut<'_>> {
        match self {
            Self::BASES => record.getReadBasesMut(),
            Self::SCORES => record.getBaseQualitiesMut(),
        }
    }
    pub fn getCRAMBytes(self, record: &CRAMCompressionRecord) -> &[u8] {
        match self {
            Self::BASES => record.getReadBases(),
            Self::SCORES => record.getQualityScores(),
        }
    }
    pub fn getCRAMBytesMut(self, record: &mut CRAMCompressionRecord) -> SAMRecordBufferMut<'_> {
        match self {
            Self::BASES => record.getReadBasesMut(),
            Self::SCORES => record.getQualityScoresMut(),
        }
    }
}
impl fmt::Display for SERIES {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
