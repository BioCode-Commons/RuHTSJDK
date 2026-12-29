//! Shared factory for text and binary SAM records.
#![allow(non_snake_case)]

use super::{BAMRecord, BAMRecordError, SAMFileHeader, SAMRecord};
use std::sync::Arc;

/// The fixed fields have already been unpacked, and both positions are
/// one-based. The factory takes ownership of the variable portion of the record.
pub trait SAMRecordFactory {
    /// Custom factories must see every record, including failed conversions.
    fn supports_read_end_projection(&self) -> bool {
        false
    }
    /// Only the ordinary lazy BAM constructor can be replaced by checks
    /// on a complete frame with two resolved reference indices.
    fn supports_validation_batches(&self) -> bool {
        false
    }
    /// Only the default factory permits delayed construction by another default instance.
    fn supports_metric_batches(&self) -> bool {
        false
    }
    /// Opt in to compact indexing of standard BAM records after all
    /// applicable validation checks have succeeded. Custom factories
    /// otherwise keep seeing the full input, including every lookahead.
    fn supports_checked_index_projection(&self) -> bool {
        false
    }
    fn createSAMRecord(&self, header: Option<Arc<SAMFileHeader>>) -> SAMRecord;

    #[allow(clippy::too_many_arguments)]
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
    ) -> Result<BAMRecord, BAMRecordError>;
}
