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

//! Compare the next records in two streams without advancing either stream.
#![allow(non_snake_case)]

use super::{
    util::{CloseableIterator, IteratorError, PeekableIterator},
    SAMRecord, SAMRecordComparator, SAMRecordError,
};
use std::{
    any::{Any, TypeId},
    borrow::Borrow,
    sync::Arc,
};

type Reader = Arc<dyn Any + Send + Sync>;

pub struct ComparableSamRecordIterator<I: Iterator, C> {
    reader: Option<Reader>,
    inner: PeekableIterator<I>,
    comparator: C,
}
impl<I, C> ComparableSamRecordIterator<I, C>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
    C: SAMRecordComparator + 'static,
{
    pub fn new(reader: Option<Reader>, source: I, comparator: C) -> Self {
        Self {
            reader,
            inner: PeekableIterator::new(source),
            comparator,
        }
    }
    pub fn fromCloseable(reader: Option<Reader>, source: I, comparator: C) -> Self
    where
        I: CloseableIterator,
    {
        Self {
            reader,
            inner: PeekableIterator::fromCloseable(source),
            comparator,
        }
    }
    pub fn getReader(&self) -> Option<&(dyn Any + Send + Sync)> {
        self.reader.as_deref()
    }
    pub fn hasNext(&self) -> bool {
        self.inner.hasNext()
    }
    pub fn peek(&self) -> Option<&SAMRecord> {
        self.inner.peek().map(Borrow::<SAMRecord>::borrow)
    }
    pub fn close(&mut self) {
        self.inner.close();
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        self.inner.remove()
    }
    pub fn compareTo<J, D>(
        &self,
        other: &ComparableSamRecordIterator<J, D>,
    ) -> Result<i32, SAMRecordError>
    where
        J: Iterator,
        J::Item: Borrow<SAMRecord>,
        D: SAMRecordComparator + 'static,
    {
        if TypeId::of::<C>() != TypeId::of::<D>() {
            return Err(SAMRecordError::IllegalState(
                "Attempt to compare two ComparableSAMRecordIterators that have different orderings internally".into()));
        }
        let a = self.peek().ok_or_else(|| {
            SAMRecordError::NullPointer("Cannot compare an exhausted SAM record iterator".into())
        })?;
        let b = other.peek().ok_or_else(|| {
            SAMRecordError::NullPointer("Cannot compare an exhausted SAM record iterator".into())
        })?;
        self.comparator.compare(a, b)
    }
    pub fn equals<J, D>(
        &self,
        other: &ComparableSamRecordIterator<J, D>,
    ) -> Result<bool, SAMRecordError>
    where
        J: Iterator,
        J::Item: Borrow<SAMRecord>,
        D: SAMRecordComparator + 'static,
    {
        if std::ptr::eq(
            std::ptr::from_ref(self).cast::<()>(),
            std::ptr::from_ref(other).cast::<()>(),
        ) {
            return Ok(true);
        }
        Ok(self.compareTo(other)? == 0)
    }
    pub fn hashCode(&self) -> Result<i32, IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "ComparableSamRecordIterator should not be hashed because it can change value",
        )))
    }
}
impl<I: Iterator, C> Iterator for ComparableSamRecordIterator<I, C> {
    type Item = I::Item;
    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next()
    }
}
impl<I: Iterator, C> CloseableIterator for ComparableSamRecordIterator<I, C> {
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
