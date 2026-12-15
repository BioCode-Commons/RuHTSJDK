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

//! SAM iteration with optional, replaceable sort-order assertions.
#![allow(non_snake_case)]

use super::{
    util::{CloseableIterator, IteratorError},
    SAMRecord, SAMRecordError, SAMSortOrderChecker, SortOrder,
};

pub trait SAMRecordIterator: CloseableIterator<Item = Result<SAMRecord, SAMRecordError>> {
    fn assertSorted(&mut self, order: Option<SortOrder>) -> &mut Self;
}

/// Native counterpart to SamReader.AssertingIterator. Each successful item
/// is owned by the caller. A snapshot retains the previous record for the
/// next comparison. Setting a new order clears that snapshot.
pub struct AssertingIterator<I> {
    inner: I,
    checker: Option<SAMSortOrderChecker>,
}
impl<I: CloseableIterator<Item = SAMRecord>> AssertingIterator<I> {
    pub fn new(inner: I) -> Self {
        Self {
            inner,
            checker: None,
        }
    }
    pub fn assertSorted(&mut self, order: impl Into<Option<SortOrder>>) -> &mut Self {
        self.checker = Some(SAMSortOrderChecker::new(order));
        self
    }
    pub fn hasNext(&mut self) -> bool {
        self.inner.hasNext()
    }
    pub fn close(&mut self) {
        self.inner.close();
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        self.inner.remove()
    }
    fn validate(&mut self, record: SAMRecord) -> Result<SAMRecord, SAMRecordError> {
        if let Some(checker) = self.checker.as_mut() {
            if let Some(
                order @ (SortOrder::coordinate | SortOrder::queryname | SortOrder::duplicate),
            ) = checker.getSortOrder()
            {
                if let (false, Some(previous)) = checker.checkAndReplace(record.clone())? {
                    return Err(SAMRecordError::IllegalState(format!(
                        "Record {} should come after {} when sorting with {order} ordering.",
                        previous.getSAMString()?,
                        record.getSAMString()?
                    )));
                }
            }
        }
        Ok(record)
    }
}
impl<I: CloseableIterator<Item = SAMRecord>> Iterator for AssertingIterator<I> {
    type Item = Result<SAMRecord, SAMRecordError>;
    fn next(&mut self) -> Option<Self::Item> {
        let record = self.inner.next()?;
        Some(self.validate(record))
    }
}
impl<I: CloseableIterator<Item = SAMRecord>> CloseableIterator for AssertingIterator<I> {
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
impl<I: CloseableIterator<Item = SAMRecord>> SAMRecordIterator for AssertingIterator<I> {
    fn assertSorted(&mut self, order: Option<SortOrder>) -> &mut Self {
        AssertingIterator::assertSorted(self, order)
    }
}
