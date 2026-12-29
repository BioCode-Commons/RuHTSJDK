/*
 * The MIT License
 *
 * Copyright (c) 2015 Tim Fennell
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

//! Retain a template if its seeded, signed Murmur3 hash is no greater
//! than the inclusive threshold for the requested proportion.
#![allow(non_snake_case)]

use super::{
    downsampling_iterator::{read_name, unsupported_remove, Counts},
    util::{CloseableIterator, IteratorError, Murmur3, PeekableIterator},
    DownsamplingIterator, SAMException, SAMRecord,
};
use std::borrow::Borrow;

pub struct ConstantMemoryDownsamplingIterator<I: Iterator> {
    input: PeekableIterator<I>,
    counts: Counts,
    hasher: Murmur3,
    threshold: i32,
}

impl<I> ConstantMemoryDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    pub fn new(source: I, proportion: f64, seed: i32) -> Result<Self, SAMException> {
        let counts = Counts::new(proportion)?;
        let span = (f64::from(u32::MAX) * proportion).round() as i64;
        let mut cursor = Self {
            input: PeekableIterator::new(source),
            counts,
            hasher: Murmur3::new(seed),
            threshold: i32::MIN.wrapping_add(span as i32),
        };
        cursor.advanceToNextAcceptedRead()?;
        Ok(cursor)
    }

    fn advanceToNextAcceptedRead(&mut self) -> Result<(), SAMException> {
        while let Some(record) = self.input.peek() {
            let name = read_name(record.borrow())?.ok_or_else(|| {
                SAMException::withClassName(
                    "java.lang.NullPointerException",
                    "Cannot invoke \"java.lang.CharSequence.length()\" because \"input\" is null",
                )
            })?;
            if self.hasher.hashUnencodedChars(name) <= self.threshold {
                break;
            }
            self.input.next();
            self.counts.recordDiscardedRecord();
        }
        Ok(())
    }
}

impl<I> Iterator for ConstantMemoryDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    type Item = Result<I::Item, SAMException>;
    fn next(&mut self) -> Option<Self::Item> {
        if !self.hasNext() {
            return None;
        }
        self.nextRecord().transpose()
    }
}
impl<I> CloseableIterator for ConstantMemoryDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    fn hasNext(&mut self) -> bool {
        self.input.hasNext()
    }
    fn close(&mut self) {}
    fn remove(&mut self) -> Result<(), IteratorError> {
        unsupported_remove()
    }
}
impl<I> DownsamplingIterator for ConstantMemoryDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    type Record = I::Item;
    /// A direct Java next() call after exhaustion returns null and still
    /// counts an acceptance because the underlying PeekableIterator does.
    fn nextRecord(&mut self) -> Result<Option<Self::Record>, SAMException> {
        let item = self.input.next();
        self.counts.recordAcceptedRecord();
        self.advanceToNextAcceptedRead()?;
        Ok(item)
    }
    fn getSeenCount(&self) -> i64 {
        self.counts.seen
    }
    fn getAcceptedCount(&self) -> i64 {
        self.counts.accepted
    }
    fn resetStatistics(&mut self) {
        self.counts.resetStatistics();
    }
    fn getTargetProportion(&self) -> f64 {
        self.counts.target
    }
}
