//! HTSJDK iterator that also exposes a single checked iterable view.
#![allow(non_snake_case)]

use super::{DelegatingIterator, IteratorError};
use std::iter::Peekable;

/// The source supplies the abstract subclass's hasNext and next operations.
pub struct IterableOnceIterator<I: Iterator> {
    inner: DelegatingIterator<I>,
    iterated: bool,
}

impl<I: Iterator> IterableOnceIterator<Peekable<I>> {
    /// The upstream default implementation of close() does nothing.
    pub fn new(source: I) -> Self {
        Self::fromDelegate(DelegatingIterator::new(source))
    }
}

impl<I: Iterator> IterableOnceIterator<I> {
    /// Use a delegate for a subclass with custom availability and close behavior.
    pub(crate) fn fromDelegate(inner: DelegatingIterator<I>) -> Self {
        Self {
            inner,
            iterated: false,
        }
    }

    /// The first call borrows this iterator at its current position.
    pub fn iterator(&mut self) -> Result<&mut Self, IteratorError> {
        if self.iterated {
            return Err(IteratorError::IllegalStateException(
                "May not call iterator() more than once on IterableOnceIterator.",
            ));
        }
        self.iterated = true;
        Ok(self)
    }

    pub fn hasNext(&mut self) -> bool {
        self.inner.hasNext()
    }

    pub fn nextOrError(&mut self) -> Result<I::Item, IteratorError> {
        self.inner.nextOrError()
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "remove() not supported",
        )))
    }

    pub fn close(&mut self) {
        self.inner.close();
    }
}

impl<I: Iterator> Iterator for IterableOnceIterator<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next()
    }
}
