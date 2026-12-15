/*
 * The MIT License
 *
 * Copyright (c) 2011 The Broad Institute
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

//! Lazy first advance and eager subsequent lookahead from HTSJDK 5.0.0.
#![allow(non_snake_case)]

use super::IteratorError;

/// A callback supplies the subclass's `advance()` implementation. Returning
/// `None` corresponds to Java's null end-of-input marker.
pub struct AbstractIterator<T, F: FnMut() -> Option<T>> {
    advance_fn: F,
    next: Option<T>,
    iterating: bool,
}

impl<T, F: FnMut() -> Option<T>> AbstractIterator<T, F> {
    pub fn new(advance: F) -> Self {
        Self {
            advance_fn: advance,
            next: None,
            iterating: false,
        }
    }

    pub fn advance(&mut self) -> Option<T> {
        (self.advance_fn)()
    }

    pub fn hasNext(&mut self) -> bool {
        if !self.iterating {
            self.next = self.advance();
            self.iterating = true;
        }
        self.next.is_some()
    }

    /// Java `next()` with explicit error reporting. Rust's `Iterator::next`
    /// represents the same exhaustion condition with `None`.
    pub fn nextOrError(&mut self) -> Result<T, IteratorError> {
        self.next().ok_or(IteratorError::NoSuchElementException)
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Remove() not supported.",
        )))
    }

    /// The slot is empty until the first call to hasNext() or next().
    pub fn peek(&self) -> Option<&T> {
        self.next.as_ref()
    }

    pub fn isIterating(&self) -> bool {
        self.iterating
    }
}

impl<T, F: FnMut() -> Option<T>> Iterator for AbstractIterator<T, F> {
    type Item = T;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.hasNext() {
            return None;
        }
        let next = self.advance();
        std::mem::replace(&mut self.next, next)
    }
}
