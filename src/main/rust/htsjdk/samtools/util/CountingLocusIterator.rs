/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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
//! A SamLocusIterator which counts the reads at every position instead of listing them.
//! There is no counterpart in HTSJDK. The traversal, i.e. the filters, the positions which are
//! returned and the moment at which each record is read, is that of [`super::SamLocusIterator`].
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMSequenceRecord, SamReader};
use super::{
    abstract_locus_iterator::{Accumulation, LocusModel, LocusResult, Targets},
    sam_locus_iterator::for_each_aligned_base,
    AbstractLocusIterator, IntervalList, Locatable, Locus,
};
use std::sync::Arc;

pub type CountingLocusIterator<'a, 'input, C> = AbstractLocusIterator<'a, 'input, CountedLocus<C>>;

// Equivalence: EQH-LOCUS-COUNTER
/// Counts the reads which SamLocusIterator would add to its loci.
pub trait LocusCounter {
    /// What is kept for one position.
    type Counts: Default;

    /// Make the counts of a finished position equal to the default. Storage may be kept.
    fn clear(counts: &mut Self::Counts);

    // Equivalence: EQH-DEFER-COUNTS
    /// At cutoff zero a counter may save the read itself, counting its
    /// observations later. The iterator still computes every locus size.
    /// A counter that stops deferring supplies its pending reads in order
    /// via resume(), before count() is called for the current read.
    fn defer(&mut self, _record: &Arc<SAMRecord>, _first: Option<i32>) -> bool {
        false
    }

    fn resume(&mut self) -> Vec<Arc<SAMRecord>> {
        Vec::new()
    }

    /// Begin the next read. The result is called for every aligned base of the read which passes
    /// the quality cutoff, in the order of the positions, with the zero-based offset of the base in
    /// the read, its one-based position and the counts of this position.
    ///
    /// `first` is the first position that has not been returned, on the sequence of this read. If
    /// it is None, every position counted so far has been returned and starts again from the
    /// default: input that is not sorted can reach a position a second time.
    fn count<'r>(
        &'r mut self,
        record: &'r Arc<SAMRecord>,
        first: Option<i32>,
    ) -> impl FnMut(i32, i32, &mut Self::Counts);
}

// Equivalence: EQH-LOCUS-COUNTER
/// A position with the counts of its reads.
pub struct CountedLocus<C: LocusCounter> {
    sequence: Arc<SAMSequenceRecord>,
    position: i32,
    size: i32,
    counts: C::Counts,
}
impl<C: LocusCounter> CountedLocus<C> {
    /// The number of reads with an aligned base at this position.
    pub fn size(&self) -> i32 {
        self.size
    }
    pub fn counts(&self) -> &C::Counts {
        &self.counts
    }
}
impl<C: LocusCounter> Locus for CountedLocus<C> {
    fn getSequenceIndex(&self) -> i32 {
        self.sequence.getSequenceIndex()
    }
    fn getPosition(&self) -> i32 {
        self.position
    }
}
impl<C: LocusCounter> Locatable for CountedLocus<C> {
    fn getContig(&self) -> Option<&str> {
        self.sequence.getSequenceName()
    }
    fn getStart(&self) -> i32 {
        self.position
    }
    fn getEnd(&self) -> i32 {
        self.position
    }
}

impl<'a, 'input, C: LocusCounter> AbstractLocusIterator<'a, 'input, CountedLocus<C>> {
    /// Access the counter shared by the loci of this iterator.
    pub fn counter_mut(&mut self) -> &mut C {
        &mut self.shared
    }

    /// As SamLocusIterator::withOptions, with the counter for its reads.
    pub fn withCounter(
        reader: &'a mut dyn SamReader<'input>,
        list: Option<&'a IntervalList>,
        useIndex: bool,
        counter: C,
    ) -> LocusResult<Self> {
        Self::with_shared(reader, list, useIndex, counter)
    }
}

impl<C: LocusCounter> LocusModel for CountedLocus<C> {
    const NAME: &'static str = "SamLocusIterator";
    const EDGE: bool = false;
    const INDELS: bool = false;
    type Shared = C;
    fn new_locus(sequence: Arc<SAMSequenceRecord>, position: i32) -> Self {
        Self {
            sequence,
            position,
            size: 0,
            counts: C::Counts::default(),
        }
    }
    fn clear(&mut self) {
        self.size = 0;
        C::clear(&mut self.counts);
    }
    fn move_to(&mut self, sequence: &Arc<SAMSequenceRecord>, position: i32) {
        if !Arc::ptr_eq(&self.sequence, sequence) {
            self.sequence = Arc::clone(sequence);
        }
        self.position = position;
    }
    fn matching_depth(&self) -> i32 {
        self.size
    }
    fn accumulate(
        span: &mut Accumulation<Self>,
        _: &mut Targets,
        counter: &mut C,
        reference: &Arc<SAMSequenceRecord>,
        record: &Arc<SAMRecord>,
        quality: i32,
        _: bool,
    ) -> LocusResult<()> {
        let first = span.first();
        span.extend(
            reference,
            record.getAlignmentStart(),
            record.getAlignmentEnd()?,
            false,
        )?;
        // See EQH-DEFER-COUNTS. Replaying the live suffix must not change
        // the sizes which have already decided the accumulation cap.
        if quality == 0 {
            if counter.defer(record, first) {
                return for_each_aligned_base(span, record, quality, |locus, _, _| {
                    locus.size += 1;
                });
            }
            if let Some(start) = first {
                for previous in counter.resume() {
                    let mut count = counter.count(&previous, first);
                    for block in previous.getAlignmentBlocks()? {
                        let at = block.getReferenceStart();
                        for i in start.wrapping_sub(at).max(0)..block.getLength() {
                            let position = at.wrapping_add(i);
                            count(
                                block.getReadStart() - 1 + i,
                                position,
                                &mut span.at(position)?.counts,
                            );
                        }
                    }
                }
            }
        }
        let mut count = counter.count(record, first);
        for_each_aligned_base(span, record, quality, |locus, offset, position| {
            locus.size += 1;
            count(offset, position, &mut locus.counts);
        })
    }
}
