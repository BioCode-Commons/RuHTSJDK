//! Supplies whole reference sequences and zero-based fragments for CRAM.
//! A missing sequence is distinct from an error while retrieving a sequence.
#![allow(non_snake_case)]
use super::ReferenceBases;
use crate::htsjdk::samtools::SAMSequenceRecord;
use std::sync::Arc;

pub trait CRAMReferenceSource {
    /// Preserve the source's failure type when a slice requests a region or a whole sequence.
    /// Existing sources report retrieval failures as invalid data.
    fn regionError(&self, message: String) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, message)
    }

    fn getReferenceBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        try_name_variants: bool,
    ) -> Result<Option<Vec<u8>>, String>;
    // Equivalence: EQH-CRAM-REFERENCE
    /// Whole-contig snapshot for the region cache. A source that can guarantee
    /// immutability may share this across successive slice conversions.
    fn getReferenceSnapshot(
        &mut self,
        sequence: &SAMSequenceRecord,
    ) -> Result<Option<Arc<Vec<u8>>>, String> {
        self.getReferenceBases(sequence, true)
            .map(|bases| bases.map(Arc::new))
    }
    /// Optional shortcut for converting a placed record. Only a previously
    /// read, immutable indexed reference can supply a window here.
    #[doc(hidden)]
    fn prefersPieces(&mut self, _sequence: &SAMSequenceRecord) -> bool {
        false
    }
    #[doc(hidden)]
    fn recordBases(
        &mut self,
        _sequence: &SAMSequenceRecord,
        _record: &crate::htsjdk::samtools::SAMRecord,
    ) -> Option<Vec<u8>> {
        None
    }
    /// The returned slice can be shorter than requested at the end of a sequence.
    fn getReferenceBasesByRegion(
        &mut self,
        sequence: &SAMSequenceRecord,
        zero_based_start: i32,
        requested_region_length: i32,
    ) -> Result<Option<Vec<u8>>, String>;
    // Equivalence: EQH-CRAM-VIEW
    /// `getReferenceBasesByRegion` for a caller that only reads. A source that keeps whole contigs
    /// which nobody can change need not copy the bases.
    #[doc(hidden)]
    fn regionBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<ReferenceBases>, String> {
        self.getReferenceBasesByRegion(sequence, start, length)
            .map(|bases| bases.map(ReferenceBases::from))
    }
}
