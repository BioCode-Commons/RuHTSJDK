//! Exclude secondary alignments. The supplementary flag alone is allowed.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy, Default)]
pub struct SecondaryAlignmentFilter;
impl SecondaryAlignmentFilter {
    pub const fn new() -> Self {
        Self
    }
}
impl SamRecordFilter for SecondaryAlignmentFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        Ok(record.isSecondaryAlignment())
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? || self.filterOut(second)?)
    }
}
