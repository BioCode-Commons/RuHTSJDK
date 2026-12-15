//! Single-use Iterable wrapper for an existing iterator.
#![allow(non_snake_case)]

use super::IteratorError;

pub struct IterableAdapter<I: Iterator> {
    source: Option<I>,
}

impl<I: Iterator> IterableAdapter<I> {
    pub fn new(source: I) -> Self {
        Self {
            source: Some(source),
        }
    }

    /// Move the original iterator out on the first call. Later calls report
    /// the same exception and message as the Java adapter.
    pub fn iterator(&mut self) -> Result<I, IteratorError> {
        self.source
            .take()
            .ok_or(IteratorError::ConcurrentModificationException(
                "iterator() can only be called once!",
            ))
    }
}

impl<I: Iterator> IntoIterator for IterableAdapter<I> {
    type Item = I::Item;
    type IntoIter = I;

    /// Consume a fresh adapter in a for loop. Use the checked `iterator()`
    /// method when a previous request might already have taken the source.
    fn into_iter(mut self) -> I {
        self.iterator()
            .expect("iterator() can only be called once!")
    }
}
