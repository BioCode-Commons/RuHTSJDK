//! Construct ordinary SAM records and lazily decoded BAM records.
#![allow(non_snake_case)]

use super::{BAMRecord, BAMRecordError, SAMFileHeader, SAMRecord, SAMRecordFactory};
use std::sync::Arc;

#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultSAMRecordFactory;

impl DefaultSAMRecordFactory {
    pub const fn new() -> Self {
        Self
    }
    pub fn getInstance() -> &'static Self {
        static INSTANCE: DefaultSAMRecordFactory = DefaultSAMRecordFactory;
        &INSTANCE
    }
}

impl SAMRecordFactory for DefaultSAMRecordFactory {
    fn supports_read_end_projection(&self) -> bool {
        true
    }
    /// Only the ordinary lazy BAM constructor can be replaced by checks
    /// on a complete frame with two resolved reference indices.
    fn supports_validation_batches(&self) -> bool {
        true
    }
    /// Only the default factory permits delayed construction by another default instance.
    fn supports_metric_batches(&self) -> bool {
        true
    }
    fn supports_checked_index_projection(&self) -> bool {
        true
    }
    fn createSAMRecord(&self, header: Option<Arc<SAMFileHeader>>) -> SAMRecord {
        SAMRecord::new(header)
    }

    fn createBAMRecord(
        &self,
        header: Option<Arc<SAMFileHeader>>,
        referenceSequenceIndex: i32,
        alignmentStart: i32,
        readNameLength: i16,
        mappingQuality: i16,
        indexingBin: i32,
        cigarLen: i32,
        flags: i32,
        readLen: i32,
        mateReferenceSequenceIndex: i32,
        mateAlignmentStart: i32,
        insertSize: i32,
        variableLengthBlock: Vec<u8>,
    ) -> Result<BAMRecord, BAMRecordError> {
        BAMRecord::new(
            header,
            referenceSequenceIndex,
            alignmentStart,
            readNameLength,
            mappingQuality,
            indexingBin,
            cigarLen,
            flags,
            readLen,
            mateReferenceSequenceIndex,
            mateAlignmentStart,
            insertSize,
            variableLengthBlock,
        )
    }
}
