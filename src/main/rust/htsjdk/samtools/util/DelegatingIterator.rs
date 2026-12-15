//! Forward iterator operations to an ordinary or resource-owning source.
#![allow(non_snake_case)]

use super::{CloseableIterator, IteratorError};
use std::iter::Peekable;

pub struct DelegatingIterator<I: Iterator> {
    source: I,
    has_next: fn(&mut I) -> bool,
    close: fn(&mut I),
    remove: fn(&mut I) -> Result<(), IteratorError>,
}

impl<I: Iterator> DelegatingIterator<Peekable<I>> {
    /// An ordinary Rust iterator requires one slot of lookahead for hasNext().
    /// Use `fromCloseable` when the source implements CloseableIterator.
    pub fn new(source: I) -> Self {
        Self {
            source: source.peekable(),
            has_next: |source| source.peek().is_some(),
            close: |_| {},
            remove: |_| Err(IteratorError::UnsupportedOperationException(Some("remove"))),
        }
    }
}

impl<I: CloseableIterator> DelegatingIterator<I> {
    /// Forward close, hasNext and remove directly, without adding lookahead.
    pub fn fromCloseable(source: I) -> Self {
        Self::withCallbacks(source, I::hasNext, I::close, I::remove)
    }
}

impl<I: Iterator> DelegatingIterator<I> {
    /// Specify operations that have no counterparts on Rust's Iterator
    /// trait, for example removal on a mutable collection iterator.
    pub fn withCallbacks(
        source: I,
        has_next: fn(&mut I) -> bool,
        close: fn(&mut I),
        remove: fn(&mut I) -> Result<(), IteratorError>,
    ) -> Self {
        Self {
            source,
            has_next,
            close,
            remove,
        }
    }

    pub fn close(&mut self) {
        (self.close)(&mut self.source);
    }

    pub fn hasNext(&mut self) -> bool {
        (self.has_next)(&mut self.source)
    }

    /// Checked counterpart to Java `next()`.
    pub fn nextOrError(&mut self) -> Result<I::Item, IteratorError> {
        self.next().ok_or(IteratorError::NoSuchElementException)
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        (self.remove)(&mut self.source)
    }
}

impl<I: Iterator> Iterator for DelegatingIterator<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        self.source.next()
    }
}

impl<I: Iterator> CloseableIterator for DelegatingIterator<I> {
    fn close(&mut self) {
        Self::close(self)
    }
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Self::remove(self)
    }
}
