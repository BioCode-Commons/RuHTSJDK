//! Exclude unpaired reads and reads outside the inclusive insert size range.
#![allow(non_snake_case)]

use super::super::{SAMException, SAMRecord, SAMRecordError};
use super::SamRecordFilter;

#[derive(Debug, Clone, Copy)]
pub struct InsertSizeFilter {
    minInsertSize: i32,
    maxInsertSize: i32,
}
impl InsertSizeFilter {
    pub fn new(minInsertSize: i32, maxInsertSize: i32) -> Result<Self, SAMException> {
        if minInsertSize > maxInsertSize {
            return Err(SAMException::withMessage(
                "Cannot have minInsertSize > maxInsertSize",
            ));
        }
        Ok(Self {
            minInsertSize,
            maxInsertSize,
        })
    }
}
impl SamRecordFilter for InsertSizeFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        if !record.getReadPairedFlag() {
            return Ok(true);
        }
        // Math.abs(int) preserves Integer.MIN_VALUE.
        let size = record.getInferredInsertSize().wrapping_abs();
        Ok(size < self.minInsertSize || size > self.maxInsertSize)
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        Ok(self.filterOut(first)? || self.filterOut(second)?)
    }
}
