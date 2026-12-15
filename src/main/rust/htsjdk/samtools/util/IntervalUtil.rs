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

//! Interval membership, ordering checks and configurable merging.
#![allow(non_snake_case)]

use super::{super::SAMSequenceDictionary, Interval, IntervalList};

pub struct IntervalUtil;

impl IntervalUtil {
    pub fn contains<'a>(
        interval: &Interval,
        sequence_name: impl Into<Option<&'a str>>,
        position: i64,
    ) -> Result<bool, &'static str> {
        let contig = interval.getContig().ok_or("Cannot invoke \"String.equals(Object)\" because the return value of \"htsjdk.samtools.util.Interval.getContig()\" is null")?;
        Ok(Some(contig) == sequence_name.into()
            && i64::from(interval.getStart()) <= position
            && position <= i64::from(interval.getEnd()))
    }

    pub fn containsInList<'a>(
        list: &IntervalList,
        sequence_name: impl Into<Option<&'a str>>,
        position: i64,
    ) -> Result<bool, String> {
        let name = sequence_name.into();
        for interval in list.uniqued()? {
            if Self::contains(&interval, name, position)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn assertOrderedNonOverlapping<'a>(
        intervals: impl IntoIterator<Item = &'a Interval>,
        dictionary: &SAMSequenceDictionary,
    ) -> Result<(), String> {
        let mut intervals = intervals.into_iter();
        let Some(mut previous) = intervals.next() else {
            return Ok(());
        };
        let mut last_index = dictionary.getSequenceIndex(previous.getContig());
        for current in intervals {
            if previous.intersects(current)? {
                return Err(format!(
                    "Intervals should not overlap: {previous}; {current}"
                ));
            }
            let index = dictionary.getSequenceIndex(current.getContig());
            if last_index > index || (last_index == index && previous.compareTo(current)? >= 0) {
                return Err(format!("Intervals not in order: {previous}; {current}"));
            }
            previous = current;
            last_index = index;
        }
        Ok(())
    }
}

/// Configuration for IntervalUtil.IntervalCombiner.
#[derive(Clone, Copy, Debug)]
pub struct IntervalCombiner {
    combine_abutting: bool,
    concatenate_names: bool,
    enforce_same_strand: bool,
}

impl Default for IntervalCombiner {
    fn default() -> Self {
        Self {
            combine_abutting: true,
            concatenate_names: true,
            enforce_same_strand: false,
        }
    }
}

impl IntervalCombiner {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn isCombineAbutting(&self) -> bool {
        self.combine_abutting
    }
    pub fn setCombineAbutting(&mut self, value: bool) -> &mut Self {
        self.combine_abutting = value;
        self
    }
    pub fn isConcatenateNames(&self) -> bool {
        self.concatenate_names
    }
    pub fn setConcatenateNames(&mut self, value: bool) -> &mut Self {
        self.concatenate_names = value;
        self
    }
    pub fn isEnforceSameStrand(&self) -> bool {
        self.enforce_same_strand
    }
    pub fn setEnforceSameStrand(&mut self, value: bool) -> &mut Self {
        self.enforce_same_strand = value;
        self
    }
    pub fn combine(&self, list: &IntervalList) -> Result<IntervalList, String> {
        let mut result = list.empty_copy()?;
        result.addall(list.getUniqueIntervalsWithOptions(
            self.combine_abutting,
            self.concatenate_names,
            self.enforce_same_strand,
        )?)?;
        Ok(result)
    }
}
