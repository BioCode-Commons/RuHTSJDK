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

//! Explicit resource management for HTSJDK iterators.
#![allow(non_snake_case)]

use std::fmt;

/// Java iterator exceptions, including the distinction between a missing
/// exception message and an empty message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IteratorError {
    NoSuchElementException,
    UnsupportedOperationException(Option<&'static str>),
    ConcurrentModificationException(&'static str),
    IllegalStateException(&'static str),
    /// A runtime exception raised directly by the Java iterator (e.g. CRAM removal).
    RuntimeException(&'static str),
}

impl IteratorError {
    pub const fn className(&self) -> &'static str {
        match self {
            Self::NoSuchElementException => "java.util.NoSuchElementException",
            Self::UnsupportedOperationException(_) => "java.lang.UnsupportedOperationException",
            Self::ConcurrentModificationException(_) => "java.util.ConcurrentModificationException",
            Self::IllegalStateException(_) => "java.lang.IllegalStateException",
            Self::RuntimeException(_) => "java.lang.RuntimeException",
        }
    }

    pub const fn getMessage(&self) -> Option<&'static str> {
        match self {
            Self::NoSuchElementException => None,
            Self::UnsupportedOperationException(message) => *message,
            Self::ConcurrentModificationException(message)
            | Self::IllegalStateException(message)
            | Self::RuntimeException(message) => Some(*message),
        }
    }
}

impl fmt::Display for IteratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or_else(|| self.className()))
    }
}

impl std::error::Error for IteratorError {}

/// Implementors should close their resources on exhaustion and make repeated
/// calls to `close` harmless. The underlying iterator controls that behavior.
pub trait CloseableIterator: Iterator {
    fn hasNext(&mut self) -> bool;
    fn close(&mut self);

    /// Default Java Iterator.remove() behavior for read-only sources.
    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some("remove")))
    }

    /// Consume the remaining elements and explicitly close the iterator.
    fn toList(&mut self) -> Vec<Self::Item> {
        let mut result = Vec::new();
        while self.hasNext() {
            let Some(item) = self.next() else { break };
            result.push(item);
        }
        self.close();
        result
    }

    /// Ordered, sequential view of the remaining items. Call `close` on the
    /// stream to run the Java onClose handler, including after partial reads.
    fn stream(&mut self) -> IteratorStream<'_, Self>
    where
        Self: Sized,
    {
        IteratorStream { source: Some(self) }
    }
}

/// Borrowed stream whose close handler runs at most once. Finishing a terminal
/// operation alone does not trigger Java Stream.close().
pub struct IteratorStream<'a, I: CloseableIterator> {
    source: Option<&'a mut I>,
}

impl<I: CloseableIterator> IteratorStream<'_, I> {
    pub fn close(&mut self) {
        if let Some(source) = self.source.take() {
            source.close();
        }
    }
}

impl<I: CloseableIterator> Iterator for IteratorStream<'_, I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        let source = self.source.as_deref_mut()?;
        if source.hasNext() {
            source.next()
        } else {
            None
        }
    }
}
