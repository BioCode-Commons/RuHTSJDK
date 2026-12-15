/*
 * The MIT License
 *
 * Copyright (c) 2012 The Broad Institute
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

//! Merge sorted, closeable input iterators using one lookahead per source.
#![allow(non_snake_case)]

use super::{CloseableIterator, IteratorError, PeekableIterator};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MergingIteratorError {
    NoSuchElementException,
    IllegalStateException(String),
}

impl MergingIteratorError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::NoSuchElementException => "java.util.NoSuchElementException",
            Self::IllegalStateException(_) => "java.lang.IllegalStateException",
        }
    }
    pub fn getMessage(&self) -> Option<&str> {
        match self {
            Self::NoSuchElementException => None,
            Self::IllegalStateException(message) => Some(message),
        }
    }
}
impl fmt::Display for MergingIteratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or_else(|| self.className()))
    }
}
impl std::error::Error for MergingIteratorError {}

/// The comparator returns a signed Java comparison result. The previous item
/// is cloned to detect unsorted input. Use shared references for large items.
/// `nextOrError` distinguishes exhausted and unsorted inputs. The Rust
/// iterator uses None for exhaustion and yields errors for ordering failures.
pub struct MergingIterator<I: CloseableIterator, F> {
    queue: Vec<PeekableIterator<I>>,
    compare: F,
    name: String,
    last: Option<I::Item>,
}

impl<I, F> MergingIterator<I, F>
where
    I: CloseableIterator,
    I::Item: Clone,
    F: Fn(&I::Item, &I::Item) -> i32,
{
    pub fn new(compare: F, inputs: impl IntoIterator<Item = I>) -> Result<Self, &'static str> {
        Self::withComparatorName(compare, inputs, std::any::type_name::<F>())
    }

    /// Supply the comparator's class name to reproduce Java diagnostics.
    pub fn withComparatorName(
        compare: F,
        inputs: impl IntoIterator<Item = I>,
        name: impl Into<String>,
    ) -> Result<Self, &'static str> {
        let mut merge = Self {
            queue: Vec::new(),
            compare,
            name: name.into(),
            last: None,
        };
        let mut inputs = inputs.into_iter().peekable();
        if inputs.peek().is_none() {
            return Err("One or more CloseableIterators must be provided.");
        }
        for input in inputs {
            merge.offer(PeekableIterator::fromCloseable(input));
        }
        Ok(merge)
    }

    fn less(&self, a: usize, b: usize) -> bool {
        // Only iterators with a non-null lookahead enter the heap.
        (self.compare)(self.queue[a].peek().unwrap(), self.queue[b].peek().unwrap()) < 0
    }

    fn offer(&mut self, mut source: PeekableIterator<I>) {
        if !source.hasNext() {
            source.close();
            return;
        }
        let mut i = self.queue.len();
        self.queue.push(source);
        while i > 0 {
            let parent = (i - 1) / 2;
            if !self.less(i, parent) {
                break;
            }
            self.queue.swap(i, parent);
            i = parent;
        }
    }

    fn poll(&mut self) -> Option<PeekableIterator<I>> {
        if self.queue.is_empty() {
            return None;
        }
        let top = self.queue.swap_remove(0);
        let mut i = 0;
        // As in PriorityQueue, choose the left child on a tie and never
        // move a replacement below a child with an equal key.
        while i < self.queue.len() / 2 {
            let mut child = i * 2 + 1;
            if child + 1 < self.queue.len() && self.less(child + 1, child) {
                child += 1;
            }
            if !self.less(child, i) {
                break;
            }
            self.queue.swap(i, child);
            i = child;
        }
        Some(top)
    }

    pub fn hasNext(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn nextOrError(&mut self) -> Result<I::Item, MergingIteratorError> {
        let mut source = self
            .poll()
            .ok_or(MergingIteratorError::NoSuchElementException)?;
        let next = source
            .next()
            .ok_or(MergingIteratorError::NoSuchElementException)?;
        if self
            .last
            .as_ref()
            .is_some_and(|last| (self.compare)(last, &next) > 0)
        {
            return Err(MergingIteratorError::IllegalStateException(format!(
                "The elements of the input Iterators are not sorted according to the comparator {}",
                self.name
            )));
        }
        self.offer(source);
        self.last = Some(next.clone());
        Ok(next)
    }

    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(None))
    }

    pub fn close(&mut self) {
        while let Some(mut input) = self.poll() {
            input.close();
        }
    }
}

impl<I, F> Iterator for MergingIterator<I, F>
where
    I: CloseableIterator,
    I::Item: Clone,
    F: Fn(&I::Item, &I::Item) -> i32,
{
    type Item = Result<I::Item, MergingIteratorError>;
    fn next(&mut self) -> Option<Self::Item> {
        self.hasNext().then(|| self.nextOrError())
    }
}

impl<I, F> CloseableIterator for MergingIterator<I, F>
where
    I: CloseableIterator,
    I::Item: Clone,
    F: Fn(&I::Item, &I::Item) -> i32,
{
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Self::remove(self)
    }
    fn close(&mut self) {
        Self::close(self)
    }
}
