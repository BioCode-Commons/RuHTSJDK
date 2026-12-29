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

//! Interval overlap queries with independent trimming of stored and query ranges.
#![allow(non_snake_case)]

use super::{IntervalTreeMap, Locatable};
use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::Hash;
use std::rc::Rc;

pub struct OverlapDetector<T> {
    cache: IntervalTreeMap<Rc<RefCell<HashSet<T>>>>,
    lhs_buffer: i32,
    rhs_buffer: i32,
}

impl<T: Clone + Eq + Hash> OverlapDetector<T> {
    pub fn new(lhs_buffer: i32, rhs_buffer: i32) -> Self {
        Self {
            cache: IntervalTreeMap::new(),
            lhs_buffer,
            rhs_buffer,
        }
    }

    pub fn create(intervals: &[T]) -> Result<Self, String>
    where
        T: Locatable,
    {
        let mut result = Self::new(0, 0);
        result.addAll(intervals, intervals)?;
        Ok(result)
    }

    pub fn addLhs(&mut self, object: T, interval: &dyn Locatable) -> Result<(), String> {
        let tree = self.cache.ensure_tree(interval.getContig());
        let start = interval.getStart().wrapping_add(self.lhs_buffer);
        let end = interval.getEnd().wrapping_sub(self.lhs_buffer);
        if start <= end {
            if let Some(set) = tree.find(start, end).and_then(|node| node.getValue()) {
                set.borrow_mut().insert(object);
            } else {
                tree.put(start, end, Rc::new(RefCell::new(HashSet::from([object]))))?;
            }
        }
        Ok(())
    }

    pub fn addLhsNullable(
        &mut self,
        object: Option<T>,
        interval: Option<&dyn Locatable>,
    ) -> Result<(), String> {
        self.addLhs(
            object.ok_or("null object")?,
            interval.ok_or("null interval")?,
        )
    }

    pub fn addAll<I: Locatable>(&mut self, objects: &[T], intervals: &[I]) -> Result<(), String> {
        if objects.len() != intervals.len() {
            return Err(format!(
                "Objects and intervals must be the same size but were {} and {}",
                objects.len(),
                intervals.len()
            ));
        }
        for (object, interval) in objects.iter().zip(intervals) {
            self.addLhs(object.clone(), interval)?;
        }
        Ok(())
    }

    pub fn addAllNullable<I: Locatable>(
        &mut self,
        objects: Option<&[T]>,
        intervals: Option<&[I]>,
    ) -> Result<(), String> {
        self.addAll(
            objects.ok_or("null objects")?,
            intervals.ok_or("null intervals")?,
        )
    }

    /// The Java API returns a set. Its iteration order is unspecified.
    pub fn getAll(&self) -> HashSet<T> {
        let mut all = HashSet::new();
        for entry in &self.cache {
            if let Some(set) = entry.getValue() {
                all.extend(set.borrow().iter().cloned());
            }
        }
        all
    }

    pub fn overlapsAny(&self, locatable: &dyn Locatable) -> bool {
        let Some(tree) = self.cache.debugGetTree(locatable.getContig()) else {
            return false;
        };
        let start = locatable.getStart().wrapping_add(self.rhs_buffer);
        let end = locatable.getEnd().wrapping_sub(self.rhs_buffer);
        // The only insertion path creates non-empty sets.
        start <= end && tree.has_overlapper(start, end)
    }

    pub fn overlapsAnyNullable(
        &self,
        locatable: Option<&dyn Locatable>,
    ) -> Result<bool, &'static str> {
        locatable
            .map(|item| self.overlapsAny(item))
            .ok_or("null locatable")
    }

    pub fn getOverlaps(&self, locatable: &dyn Locatable) -> HashSet<T> {
        let mut matches = HashSet::new();
        self.for_each_overlap(locatable, |object| {
            matches.insert(object.clone());
        });
        matches
    }

    // Equivalence: EQH-OVERLAP-DETECTOR
    /// The elements of [`Self::getOverlaps`] without building the set. The stored ranges come in
    /// the order of their coordinates. An object that was added with several ranges is passed once
    /// for each that overlaps. The callback must not add to this detector.
    pub fn for_each_overlap(&self, locatable: &dyn Locatable, mut visit: impl FnMut(&T)) {
        let Some(tree) = self.cache.debugGetTree(locatable.getContig()) else {
            return;
        };
        let start = locatable.getStart().wrapping_add(self.rhs_buffer);
        let end = locatable.getEnd().wrapping_sub(self.rhs_buffer);
        if start <= end {
            tree.for_each_overlapper(start, end, |set| set.borrow().iter().for_each(&mut visit));
        }
    }

    pub fn getOverlapsNullable(
        &self,
        locatable: Option<&dyn Locatable>,
    ) -> Result<HashSet<T>, &'static str> {
        locatable
            .map(|item| self.getOverlaps(item))
            .ok_or("null locatable")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::util::Interval;

    #[test]
    fn each_overlapping_range_passes_its_objects() {
        let mut detector = OverlapDetector::new(-2, 1);
        let ranges = [(20, 30), (1, 5), (20, 30), (8, 12)];
        for (object, (start, end)) in ["b", "a", "c", "a"].into_iter().zip(ranges) {
            let range = Interval::new("chr", start, end);
            detector.addLhs(object, &range).unwrap();
        }
        let mut seen = Vec::new();
        let query = Interval::new("chr", 6, 20);
        detector.for_each_overlap(&query, |&object| seen.push(object));
        // The ranges grow by two and the query shrinks to 7-19, so 1-5 just touches it.
        seen[2..].sort_unstable();
        assert_eq!(seen, ["a", "a", "b", "c"]);
        assert_eq!(detector.getOverlaps(&query), HashSet::from(["a", "b", "c"]));
        detector.for_each_overlap(&Interval::new("other", 1, 50), |_| panic!("no such contig"));
    }
}
