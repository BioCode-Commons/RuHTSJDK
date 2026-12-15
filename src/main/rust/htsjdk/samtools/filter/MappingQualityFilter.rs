//! Discard reads below an inclusive MAPQ threshold.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy)]
pub struct MappingQualityFilter {
    minimumMappingQuality: i32,
}
impl MappingQualityFilter {
    pub const fn new(minimumMappingQuality: i32) -> Self {
        Self {
            minimumMappingQuality,
        }
    }
}
impl SamRecordFilter for MappingQualityFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        Ok(record.getMappingQuality() < self.minimumMappingQuality)
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? || self.filterOut(second)?)
    }
}
