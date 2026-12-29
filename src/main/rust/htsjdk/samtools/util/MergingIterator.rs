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

    fn compare_at(&self, a: usize, b: usize) -> i32 {
        // Only iterators with a non-null lookahead enter the heap.
        (self.compare)(self.queue[a].peek().unwrap(), self.queue[b].peek().unwrap())
    }

    fn offer(&mut self, mut source: PeekableIterator<I>) {
        if !source.hasNext() {
            source.close();
            return;
        }
        // Compare before committing the new head. If a user comparator
        // fails, the source must not be visible on the next call.
        let mut target = self.queue.len();
        while target > 0 {
            let parent = (target - 1) / 2;
            if (self.compare)(source.peek().unwrap(), self.queue[parent].peek().unwrap()) >= 0 {
                break;
            }
            target = parent;
        }
        let mut i = self.queue.len();
        self.queue.push(source);
        while i > target {
            let parent = (i - 1) / 2;
            self.queue.swap(i, parent);
            i = parent;
        }
    }

    fn poll(&mut self) -> Option<PeekableIterator<I>> {
        // PriorityQueue removes the tail before comparing its replacement
        // with a child. A failed first comparison still leaves the head.
        let tail = self.queue.pop()?;
        if self.queue.is_empty() {
            return Some(tail);
        }
        let mut i = 0;
        // As in PriorityQueue, choose the left child on a tie and never
        // move a replacement below a child with an equal key.
        while i < self.queue.len() / 2 {
            let mut child = i * 2 + 1;
            if child + 1 < self.queue.len() && self.compare_at(child, child + 1) > 0 {
                child += 1;
            }
            if (self.compare)(tail.peek().unwrap(), self.queue[child].peek().unwrap()) <= 0 {
                break;
            }
            self.queue.swap(i, child);
            i = child;
        }
        Some(std::mem::replace(&mut self.queue[i], tail))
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
        // The Java queue iterator closes the current head before it removes
        // it. Keep the head available if the source fails during close.
        while let Some(input) = self.queue.first_mut() {
            input.close();
            self.poll();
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
