/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Sequential and indexed access to reference sequences.
#![allow(non_snake_case)]

use super::super::{util::Locatable, SAMException, SAMSequenceDictionary};
use super::{ContigIdentity, ReferenceSequence};
use std::io;

/// The caller owns the reference source. Absence of a dictionary or sequence
/// is represented by `None`. Subsequence coordinates are one-based and inclusive.
pub trait ReferenceSequenceFile {
    /// The dictionary beside the file is read by the first call, which can fail.
    fn getSequenceDictionary(&self) -> Result<Option<&SAMSequenceDictionary>, SAMException>;
    fn nextSequence(&mut self) -> Result<Option<ReferenceSequence>, SAMException>;
    fn reset(&mut self) -> Result<(), SAMException>;
    fn isIndexed(&self) -> bool;
    fn getSequence(&mut self, contig: &str) -> Result<Option<ReferenceSequence>, SAMException>;
    /// Visit the bytes of getSequence in order without requiring a contig-sized
    /// allocation. A false return means the contig was absent. The callback can
    /// run before a later read fails, so only use its results on success.
    fn visit_sequence_chunks(
        &mut self,
        contig: &str,
        visit: &mut dyn FnMut(i32, &[u8]),
    ) -> Result<bool, SAMException> {
        let Some(sequence) = self.getSequence(contig)? else {
            return Ok(false);
        };
        visit(sequence.getContigIndex(), sequence.getBases());
        Ok(true)
    }
    fn getSubsequenceAt(
        &mut self,
        contig: &str,
        start: i64,
        stop: i64,
    ) -> Result<Option<ReferenceSequence>, SAMException>;
    fn getSubsequenceAtLocation(
        &mut self,
        location: &dyn Locatable,
    ) -> Result<Option<ReferenceSequence>, SAMException> {
        let name = location
            .getContig()
            .ok_or_else(|| SAMException::withMessage("Missing reference contig"))?;
        self.getSubsequenceAt(
            name,
            i64::from(location.getStart()),
            i64::from(location.getEnd()),
        )
    }
    /// Where the bases of a contig come from, if two files that give the same answer have the
    /// same bases, and the file showed no damage so far. None for a small contig.
    #[doc(hidden)]
    fn contig_identity(&self, _contig: &str) -> Option<ContigIdentity> {
        None
    }
    fn toString(&self) -> String;
    fn close(&mut self) -> io::Result<()>;
}
