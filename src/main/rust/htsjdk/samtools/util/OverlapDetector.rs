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
        start <= end && tree.minOverlapper(start, end).is_some()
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
        let Some(tree) = self.cache.debugGetTree(locatable.getContig()) else {
            return matches;
        };
        let start = locatable.getStart().wrapping_add(self.rhs_buffer);
        let end = locatable.getEnd().wrapping_sub(self.rhs_buffer);
        if start <= end {
            for node in tree.overlappers(start, end) {
                if let Some(set) = node.getValue() {
                    matches.extend(set.borrow().iter().cloned());
                }
            }
        }
        matches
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
