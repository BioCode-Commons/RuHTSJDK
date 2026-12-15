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

//! Eager lookahead with nullable peek and next results.
#![allow(non_snake_case)]

use super::{CloseableIterator, IteratorError};

pub struct PeekableIterator<I: Iterator> {
    source: I,
    next_object: Option<I::Item>,
    advance: fn(&mut I) -> Option<I::Item>,
    close: fn(&mut I),
}

impl<I: Iterator> PeekableIterator<I> {
    /// Source with no explicit close operation. Construction reads the first item.
    pub fn new(source: I) -> Self {
        Self::withClose(source, |_| {})
    }

    /// Supply the close callback for an iterator with independent cleanup.
    pub fn withClose(source: I, close: fn(&mut I)) -> Self {
        Self::wrap(source, I::next, close)
    }

    fn wrap(mut source: I, advance: fn(&mut I) -> Option<I::Item>, close: fn(&mut I)) -> Self {
        let next_object = advance(&mut source);
        Self {
            source,
            next_object,
            advance,
            close,
        }
    }

    /// Closing delegates to the source and leaves an already fetched item intact.
    pub fn close(&mut self) {
        (self.close)(&mut self.source)
    }

    pub fn hasNext(&self) -> bool {
        self.next_object.is_some()
    }

    pub fn peek(&self) -> Option<&I::Item> {
        self.next_object.as_ref()
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Not supported: remove",
        )))
    }
}

impl<I: CloseableIterator> PeekableIterator<I> {
    /// Forward the source's hasNext and close calls explicitly.
    pub fn fromCloseable(source: I) -> Self {
        Self::wrap(
            source,
            |source| {
                if source.hasNext() {
                    source.next()
                } else {
                    None
                }
            },
            I::close,
        )
    }
}

impl<I: Iterator> Iterator for PeekableIterator<I> {
    type Item = I::Item;

    /// The Java method returns null at exhaustion and attempts another advance.
    fn next(&mut self) -> Option<Self::Item> {
        let next = (self.advance)(&mut self.source);
        std::mem::replace(&mut self.next_object, next)
    }
}

impl<I: Iterator> CloseableIterator for PeekableIterator<I> {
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
