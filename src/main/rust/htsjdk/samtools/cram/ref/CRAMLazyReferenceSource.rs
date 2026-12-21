/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Placeholder reference source for CRAM operations that do not fetch
//! reference bases. Both access methods fail only when actually requested.
#![allow(non_snake_case)]
use super::CRAMReferenceSource;
use crate::htsjdk::samtools::SAMSequenceRecord;

#[derive(Clone, Copy, Debug, Default)]
pub struct CRAMLazyReferenceSource;
impl CRAMLazyReferenceSource {
    pub const fn new() -> Self {
        Self
    }
    fn missing(record: &SAMSequenceRecord) -> String {
        format!(
            "A reference must be supplied that includes the reference sequence for {}.",
            record.getSequenceName().unwrap_or("null")
        )
    }
}
impl CRAMReferenceSource for CRAMLazyReferenceSource {
    fn regionError(&self, message: String) -> std::io::Error {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            crate::htsjdk::samtools::SAMRecordError::IllegalArgument(message),
        )
    }
    fn getReferenceBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        _try_name_variants: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        Err(Self::missing(sequence))
    }
    fn getReferenceBasesByRegion(
        &mut self,
        sequence: &SAMSequenceRecord,
        _zero_based_start: i32,
        _requested_region_length: i32,
    ) -> Result<Option<Vec<u8>>, String> {
        Err(Self::missing(sequence))
    }
}
