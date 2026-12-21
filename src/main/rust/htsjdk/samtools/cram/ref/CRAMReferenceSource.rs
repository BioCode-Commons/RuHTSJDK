//! Supplies whole reference sequences and zero-based fragments for CRAM.
//! A missing sequence is distinct from an error while retrieving a sequence.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::SAMSequenceRecord;

pub trait CRAMReferenceSource {
    /// Preserve the source's failure type when a slice requests a region.
    /// Existing sources report retrieval failures as invalid data.
    fn regionError(&self, message: String) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, message)
    }

    fn getReferenceBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        try_name_variants: bool,
    ) -> Result<Option<Vec<u8>>, String>;
    /// The returned slice can be shorter than requested at the end of a sequence.
    fn getReferenceBasesByRegion(
        &mut self,
        sequence: &SAMSequenceRecord,
        zero_based_start: i32,
        requested_region_length: i32,
    ) -> Result<Option<Vec<u8>>, String>;
}
