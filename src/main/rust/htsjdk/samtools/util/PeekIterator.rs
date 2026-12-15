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

//! Non-destructive lookahead with an explicit error on a peek past the end.
#![allow(non_snake_case)]

use super::IteratorError;
use std::iter::Peekable;

pub struct PeekIterator<I: Iterator> {
    source: Peekable<I>,
    peeked: Option<I::Item>,
}

impl<I: Iterator> PeekIterator<I> {
    pub fn new(source: I) -> Self {
        Self {
            source: source.peekable(),
            peeked: None,
        }
    }

    pub fn hasNext(&mut self) -> bool {
        self.peeked.is_some() || self.source.peek().is_some()
    }

    pub fn nextOrError(&mut self) -> Result<I::Item, IteratorError> {
        self.next().ok_or(IteratorError::NoSuchElementException)
    }

    pub fn peek(&mut self) -> Result<&I::Item, IteratorError> {
        if self.peeked.is_none() {
            self.peeked = self.source.next();
        }
        self.peeked
            .as_ref()
            .ok_or(IteratorError::NoSuchElementException)
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(None))
    }

    /// A hasNext() check leaves the next item accessible here. A successful
    /// peek() moves that item out of the source and into this wrapper.
    pub fn getUnderlyingIterator(&mut self) -> &mut Peekable<I> {
        &mut self.source
    }
}

impl<I: Iterator> Iterator for PeekIterator<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        self.peeked.take().or_else(|| self.source.next())
    }
}
