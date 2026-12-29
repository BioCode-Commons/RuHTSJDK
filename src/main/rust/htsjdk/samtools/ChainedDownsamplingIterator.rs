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

//! Feed a constant-memory hash sample into the high-accuracy sampler.
//! Each batch adjusts its target by the fraction accepted upstream.
#![allow(non_snake_case)]

use super::{
    util::{CloseableIterator, IteratorError},
    ConstantMemoryDownsamplingIterator, DownsamplingIterator, HighAccuracyDownsamplingIterator,
    SAMException, SAMRecord,
};
use std::borrow::Borrow;

pub struct ChainedDownsamplingIterator<I: Iterator> {
    inner: HighAccuracyDownsamplingIterator<I>,
}

impl<I> ChainedDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    pub const MIN_ACCURATE_INPUT_READS: i32 = 50000;
    pub fn new(source: I, proportion: f64, seed: i32) -> Result<Self, SAMException> {
        let adjusted = Self::adjustProportion(proportion);
        let first = ConstantMemoryDownsamplingIterator::new(source, adjusted, seed)?;
        let inner = HighAccuracyDownsamplingIterator::chained(first, proportion, seed)?;
        Ok(Self { inner })
    }
    fn adjustProportion(p: f64) -> f64 {
        let adjustment = 3.3 * (p / f64::from(Self::MIN_ACCURATE_INPUT_READS)).sqrt();
        // Preserve NaN through Java Math.min.
        (p + adjustment).clamp(f64::NEG_INFINITY, 1.0)
    }
    pub fn setTargetAccuracy(&mut self, accuracy: f64) -> Result<&mut Self, SAMException> {
        self.inner.setTargetAccuracy(accuracy)?;
        Ok(self)
    }
}
impl<I> Iterator for ChainedDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    type Item = Result<I::Item, SAMException>;
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next()
    }
}
impl<I> CloseableIterator for ChainedDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    fn hasNext(&mut self) -> bool {
        self.inner.hasNext()
    }
    fn close(&mut self) {
        self.inner.close();
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        self.inner.remove()
    }
}
impl<I> DownsamplingIterator for ChainedDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    type Record = I::Item;
    fn nextRecord(&mut self) -> Result<Option<Self::Record>, SAMException> {
        self.inner.nextRecord()
    }
    fn getSeenCount(&self) -> i64 {
        self.inner.getSeenCount()
    }
    fn getAcceptedCount(&self) -> i64 {
        self.inner.getAcceptedCount()
    }
    fn resetStatistics(&mut self) {
        self.inner.resetStatistics();
    }
    fn getTargetProportion(&self) -> f64 {
        self.inner.getTargetProportion()
    }
    fn isHigherAccuracy(&self) -> bool {
        self.inner.isHigherAccuracy()
    }
}
