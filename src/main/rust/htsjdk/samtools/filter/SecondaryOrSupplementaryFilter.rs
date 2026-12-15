//! Exclude secondary and supplementary alignments.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy, Default)]
pub struct SecondaryOrSupplementaryFilter;
impl SecondaryOrSupplementaryFilter {
    pub const fn new() -> Self {
        Self
    }
}
impl SamRecordFilter for SecondaryOrSupplementaryFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        Ok(record.isSecondaryOrSupplementary())
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? || self.filterOut(second)?)
    }
}
