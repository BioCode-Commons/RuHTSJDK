/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Forward-only sequence mask over a snapshot of the unique intervals.
//! Store runs of set bits so that a short interval on a long chromosome
//! consumes space proportional to the number of intervals.
#![allow(non_snake_case)]

use super::{super::SAMFileHeader, IntervalList, ReferenceSequenceMask};
use std::cell::Cell;

#[derive(Debug)]
struct Run {
    index: i32,
    start: i32,
    end: i32,
}

// Equivalence: EQH-INTERVAL-MASK
#[derive(Debug)]
pub struct IntervalListReferenceSequenceMask<'a> {
    header: &'a SAMFileHeader,
    runs: Vec<Run>,
    current: Cell<i32>,
    first: Cell<usize>,
    next: Cell<usize>,
    /// The last result of `locate`, where the next search starts.
    located: Cell<usize>,
}

impl<'a> IntervalListReferenceSequenceMask<'a> {
    pub fn new(list: &'a IntervalList) -> Result<Self, String> {
        let header = list.getHeader();
        let runs = list
            .uniqued()?
            .into_iter()
            .map(|interval| Run {
                index: header.getSequenceIndex(interval.getContig()),
                start: interval.getStart(),
                end: interval.getEnd(),
            })
            .collect();
        Ok(Self {
            header,
            runs,
            current: Cell::new(-1),
            first: Cell::new(0),
            next: Cell::new(0),
            located: Cell::new(0),
        })
    }

    // Equivalence: EQH-INTERVAL-MASK
    #[inline]
    fn ensure_loaded(&self, index: i32) -> Result<&[Run], String> {
        let current = self.current.get();
        if index < current {
            return Err(format!(
                "Cannot look at an earlier sequence.  Current: {current}; requested: {index}"
            ));
        }
        if index > current {
            self.first.set(self.next.get());
            while let Some(run) = self.runs.get(self.next.get()) {
                if run.index > index {
                    break;
                }
                if run.index < index {
                    self.first.set(self.next.get() + 1);
                } else {
                    // Preserve BitSet.set(fromIndex, toIndex) boundary errors.
                    let start = run.start;
                    let end = run.end.wrapping_add(1);
                    if start < 0 {
                        return Err(format!("fromIndex < 0: {start}"));
                    }
                    if end < 0 {
                        return Err(format!("toIndex < 0: {end}"));
                    }
                    if start > end {
                        return Err(format!("fromIndex: {start} > toIndex: {end}"));
                    }
                }
                self.next.set(self.next.get() + 1);
            }
            self.current.set(index);
        }
        Ok(&self.runs[self.first.get()..self.next.get()])
    }

    // Equivalence: EQH-INTERVAL-MASK
    /// The number of runs that end before the position. The runs of a sequence are disjoint and
    /// none ends before it starts by more than one, so their ends ascend and only one index
    /// passes the test below. A query near the last one needs no search.
    #[inline]
    fn locate(&self, runs: &[Run], position: i32) -> usize {
        let is_result = |i: usize| {
            i <= runs.len()
                && (i == 0 || runs[i - 1].end < position)
                && runs.get(i).is_none_or(|run| run.end >= position)
        };
        let last = self.located.get();
        if is_result(last) {
            return last;
        }
        let result = if is_result(last + 1) {
            last + 1
        } else {
            runs.partition_point(|run| run.end < position)
        };
        self.located.set(result);
        result
    }

    #[inline]
    pub fn get(&self, sequence_index: i32, position: i32) -> Result<bool, String> {
        let runs = self.ensure_loaded(sequence_index)?;
        if position < 0 {
            return Err(format!("bitIndex < 0: {position}"));
        }
        let i = self.locate(runs, position);
        Ok(runs.get(i).is_some_and(|r| r.start <= position))
    }

    pub fn nextPosition(&self, sequence_index: i32, position: i32) -> Result<i32, String> {
        let runs = self.ensure_loaded(sequence_index)?;
        let from = position.wrapping_add(1);
        if from < 0 {
            return Err(format!("fromIndex < 0: {from}"));
        }
        let i = self.locate(runs, from);
        // Empty intervals still count toward the reported maximum position.
        Ok(runs[i..]
            .iter()
            .find(|r| r.start <= r.end)
            .map_or(-1, |r| from.max(r.start)))
    }
    pub fn getMaxSequenceIndex(&self) -> i32 {
        self.runs.last().map_or(-1, |r| r.index)
    }
    pub fn getMaxPosition(&self) -> Result<i32, &'static str> {
        Ok(self.runs.last().map_or(0, |r| r.end))
    }
    pub fn getHeader(&self) -> &SAMFileHeader {
        self.header
    }
}

impl ReferenceSequenceMask for IntervalListReferenceSequenceMask<'_> {
    fn get(&self, sequence_index: i32, position: i32) -> Result<bool, String> {
        Self::get(self, sequence_index, position)
    }
    fn nextPosition(&self, sequence_index: i32, position: i32) -> Result<i32, String> {
        Self::nextPosition(self, sequence_index, position)
    }
    fn getMaxSequenceIndex(&self) -> i32 {
        Self::getMaxSequenceIndex(self)
    }
    fn getMaxPosition(&self) -> Result<i32, &'static str> {
        Self::getMaxPosition(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{util::Interval, SAMSequenceRecord};

    /// Forward, backward and random queries, and some on the next sequence.
    #[test]
    fn answers_do_not_depend_on_the_order_of_the_queries() {
        let mut seed = 9_u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        for round in 0..400 {
            let mut header = SAMFileHeader::new();
            for name in ["a", "b"] {
                let sequence = SAMSequenceRecord::new(name, 1000).unwrap();
                header.addSequence(sequence).unwrap();
            }
            let mut list = IntervalList::new(header);
            for _ in 0..random(9) {
                let start = 1 + random(80) as i32;
                let end = start + random(9) as i32 - 1;
                let name = ["a", "b"][random(2)];
                list.add(Interval::new(name, start, end)).unwrap();
            }
            let ranges = list.uniqued().unwrap().getIntervals().to_vec();
            let mask = IntervalListReferenceSequenceMask::new(&list).unwrap();
            let mut position = 0;
            for i in 0..200 {
                position = match round % 3 {
                    0 => i % 100,
                    1 => random(100) as i32,
                    _ => (position + random(5) as i32 - 2).max(0),
                };
                let (index, name) = [(0, "a"), (1, "b")][usize::from(i >= 100)];
                let set = |p: i32| {
                    let mut ranges = ranges.iter().filter(|r| r.getContig() == Some(name));
                    ranges.any(|r| r.getStart() <= p && p <= r.getEnd())
                };
                assert_eq!(mask.get(index, position), Ok(set(position)));
                let next = (position + 1..200).find(|&p| set(p)).unwrap_or(-1);
                assert_eq!(mask.nextPosition(index, position), Ok(next));
            }
        }
    }
}
