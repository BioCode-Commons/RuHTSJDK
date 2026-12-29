/*
 * The MIT License
 *
 * Copyright (c) 2015 The Broad Institute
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

//! The common template-sampling contract. Input records may be owned or
//! borrowed. Statistics include all lookahead performed by the strategy.
#![allow(non_snake_case)]

use super::{
    util::{CloseableIterator, IteratorError},
    SAMException, SAMRecord,
};
use std::borrow::Borrow;

/// The Java next() entry point is nextRecord(). The Rust Iterator facade
/// checks availability first, so it can be used directly in a for loop.
pub trait DownsamplingIterator:
    CloseableIterator<Item = Result<Self::Record, SAMException>>
{
    type Record: Borrow<SAMRecord>;

    fn nextRecord(&mut self) -> Result<Option<Self::Record>, SAMException>;
    fn getSeenCount(&self) -> i64;
    fn getAcceptedCount(&self) -> i64;
    fn getDiscardedCount(&self) -> i64 {
        self.getSeenCount().wrapping_sub(self.getAcceptedCount())
    }
    fn getDiscardedFraction(&self) -> f64 {
        self.getDiscardedCount() as f64 / self.getSeenCount() as f64
    }
    fn getAcceptedFraction(&self) -> f64 {
        self.getAcceptedCount() as f64 / self.getSeenCount() as f64
    }
    fn resetStatistics(&mut self);
    fn getTargetProportion(&self) -> f64;
    fn isHigherAccuracy(&self) -> bool {
        false
    }
}

pub(super) fn illegal_argument(message: &str) -> SAMException {
    SAMException::withClassName("java.lang.IllegalArgumentException", message)
}

/// `getReadName()`, which fails here for a name that lies outside its record.
pub(super) fn read_name(record: &SAMRecord) -> Result<Option<&str>, SAMException> {
    record
        .tryGetReadName()
        .map_err(|e| SAMException::withClassName(e.className(), e.to_string()))
}

pub(super) struct Counts {
    pub(super) target: f64,
    pub(super) accepted: i64,
    pub(super) seen: i64,
}

impl Counts {
    pub(super) fn new(target: f64) -> Result<Self, SAMException> {
        if target < 0.0 {
            return Err(illegal_argument("targetProportion must be >= 0"));
        }
        if target > 1.0 {
            return Err(illegal_argument("targetProportion must be <= 1"));
        }
        Ok(Self {
            target,
            accepted: 0,
            seen: 0,
        })
    }
    pub(super) fn resetStatistics(&mut self) {
        self.accepted = 0;
        self.seen = 0;
    }
    pub(super) fn recordDiscardedRecord(&mut self) {
        self.recordDiscardRecords(1);
    }
    pub(super) fn recordAcceptedRecord(&mut self) {
        self.recordAcceptedRecords(1);
    }
    pub(super) fn recordDiscardRecords(&mut self, n: i64) {
        self.seen = self.seen.wrapping_add(n);
    }
    pub(super) fn recordAcceptedRecords(&mut self, n: i64) {
        self.seen = self.seen.wrapping_add(n);
        self.accepted = self.accepted.wrapping_add(n);
    }
}

pub(super) fn unsupported_remove() -> Result<(), IteratorError> {
    Err(IteratorError::UnsupportedOperationException(Some(
        "remove() not supported in DownsamplingIterators",
    )))
}
