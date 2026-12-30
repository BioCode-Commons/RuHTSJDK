/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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

//! Traverse loci containing the beginning and exclusive end of each
//! alignment block, clipped to the requested intervals.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError, SAMSequenceRecord};
use super::{
    abstract_locus_iterator::{Accumulation, LocusModel, Targets},
    AbstractLocusInfo, AbstractLocusIterator, EdgingRecordAndOffset, Interval,
    IntervalCoordinateComparator, Locatable, LocusIteratorError,
};
use std::sync::Arc;

type EdgeInfo = AbstractLocusInfo<EdgingRecordAndOffset>;
pub type EdgeReadIterator<'a, 'input> =
    AbstractLocusIterator<'a, 'input, AbstractLocusInfo<EdgingRecordAndOffset>>;

fn advance_interval(targets: &mut Targets, record: &SAMRecord) -> Result<bool, SAMRecordError> {
    let Some(intervals) = &targets.intervals else {
        return Ok(false);
    };
    if intervals.is_empty() {
        return Ok(false);
    }
    let query = Interval::new(record.getContig(), record.getStart(), record.getEnd()?);
    let comparator = IntervalCoordinateComparator::fromHeader(&targets.header);
    while let Some(next) = intervals.get(targets.cursor + 1) {
        if comparator.compare(&query, next) <= 0 {
            break;
        }
        targets.cursor += 1;
    }
    Ok(intervals[targets.cursor].contains(Some(&query)))
}

fn add_edges(
    span: &mut Accumulation<EdgeInfo>,
    record: &Arc<SAMRecord>,
    read_offset: i32,
    start: i32,
    exclusive_end: i32,
) -> Result<(), LocusIteratorError> {
    let length = exclusive_end.wrapping_sub(start);
    let begin = EdgeInfo::createRecordAndOffset(record, read_offset, length, start)?;
    let end = EdgingRecordAndOffset::createEndRecord(&begin);
    // HTSJDK indexes the queue relative to the record's alignment start,
    // even if the previous reference position is still in the accumulator.
    let origin = span
        .first()
        .ok_or_else(|| LocusIteratorError::Index("Index 0 out of bounds for length 0".into()))?;
    let slot = origin.wrapping_add(start.wrapping_sub(record.getAlignmentStart()));
    span.at(slot)?.add(begin);
    span.at(slot.wrapping_add(length))?.add(end);
    Ok(())
}

impl LocusModel for EdgeInfo {
    const NAME: &'static str = "EdgeReadIterator";
    const EDGE: bool = true;
    fn new_locus(sequence: Arc<SAMSequenceRecord>, position: i32) -> Self {
        Self::new(sequence, position)
    }
    fn matching_depth(&self) -> i32 {
        self.size()
    }
    type Entry = EdgingRecordAndOffset;
    fn createRecordAndOffset(
        record: &Arc<SAMRecord>,
        read_offset: i32,
        length: i32,
        ref_pos: i32,
    ) -> Result<Self::Entry, LocusIteratorError> {
        EdgingRecordAndOffset::createBeginRecord(record.clone(), read_offset, length, ref_pos)
            .map_err(|s| SAMRecordError::IllegalArgument(s.into()).into())
    }
    fn accumulateIndels(
        _: &mut Accumulation<Self>,
        _: &Arc<SAMRecord>,
        _: i32,
        _: Option<&[u8]>,
    ) -> Result<(), LocusIteratorError> {
        Err(SAMRecordError::UnsupportedOperation(
            "Indels accumulation is not supported for EdgeReadIterator.".into(),
        )
        .into())
    }
    fn accumulate(
        span: &mut Accumulation<Self>,
        targets: &mut Targets,
        reference: Arc<SAMSequenceRecord>,
        record: &Arc<SAMRecord>,
        _: i32,
        _: bool,
    ) -> Result<(), LocusIteratorError> {
        let clip = targets.intervals.is_some() && !advance_interval(targets, record)?;
        for block in record.getAlignmentBlocks()? {
            let offset = block.getReadStart().wrapping_sub(1);
            let start = block.getReferenceStart();
            let end = start.wrapping_add(block.getLength());
            span.extend(reference.clone(), record.getAlignmentStart(), end, false);
            if let Some(detector) = targets.detector.as_ref().filter(|_| clip) {
                // The query includes the exclusive end to preserve the zero-length
                // event at a target beginning immediately after this block.
                let query = Interval::new(record.getContig(), start, end);
                for interval in detector.getOverlaps(&query) {
                    let left = start.max(interval.getStart());
                    let right = if end > interval.getEnd() {
                        interval.getEnd().wrapping_add(1)
                    } else {
                        end
                    };
                    add_edges(
                        span,
                        record,
                        offset.wrapping_add(left.wrapping_sub(start)),
                        left,
                        right,
                    )?;
                }
            } else {
                add_edges(span, record, offset, start, end)?;
            }
        }
        Ok(())
    }
}
