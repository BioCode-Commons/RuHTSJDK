/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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
//! Dense storage for the loci which a locus iterator accumulates.
//! There is no counterpart in HTSJDK, whose accumulator is a list with one element for every
//! position between its first and its last locus.

use super::heap_limit;
use std::collections::VecDeque;

const PAGE_BITS: u32 = 6;
const PAGE: usize = 1 << PAGE_BITS;

type Page<K> = Box<[Option<K>; PAGE]>;

fn page_of(position: i64) -> i64 {
    position >> PAGE_BITS
}
fn slot_of(position: i64) -> usize {
    position as usize % PAGE
}

// Equivalence: EQH-LOCUS-PAGES
/// A map from positions to loci. The pages of a window of positions lie in a queue, so that an
/// access costs two index calculations. A page exists only where a locus was stored: a long
/// reference skip costs one pointer for every 64 positions.
pub(super) struct LocusSlots<K> {
    /// The number of the first page in the queue.
    first: i64,
    pages: VecDeque<Option<Page<K>>>,
    /// Empty pages for later use.
    spare: Vec<Page<K>>,
    /// Pages in the queue, and how many there can be.
    used: u64,
    limit: u64,
}

/// What HTSJDK holds at least for each position between its first and its last locus: 32 bytes for
/// the object, 24 for its list and 416 for the array of the list, which has 100 places.
const LOCUS_BYTES: u64 = 472;

impl<K> LocusSlots<K> {
    pub(super) fn new() -> Self {
        Self {
            first: 0,
            pages: VecDeque::new(),
            spare: Vec::new(),
            used: 0,
            // Only part of the first and the last page can lie between these loci.
            limit: heap_limit::capacity(LOCUS_BYTES * PAGE as u64) + 2,
        }
    }

    fn index(&self, position: i64) -> usize {
        // A page before the queue becomes an index after its end.
        (page_of(position) - self.first) as usize
    }

    pub(super) fn get(&self, position: i64) -> Option<&K> {
        self.pages.get(self.index(position))?.as_ref()?[slot_of(position)].as_ref()
    }

    pub(super) fn take(&mut self, position: i64) -> Option<K> {
        let index = self.index(position);
        self.pages.get_mut(index)?.as_mut()?[slot_of(position)].take()
    }

    /// The places for the loci from this position to the end of its page. They may be empty.
    /// There are none if the loci of HTSJDK would not fit into the heap.
    #[inline]
    pub(super) fn slots(&mut self, position: i64) -> Option<&mut [Option<K>]> {
        let index = self.index(position);
        if !matches!(self.pages.get(index), Some(Some(_))) {
            if self.used >= self.limit {
                return None;
            }
            self.add_page(position);
        }
        let index = self.index(position);
        let page = self.pages[index].as_mut().expect("page was added");
        Some(&mut page[slot_of(position)..])
    }

    #[cold]
    fn add_page(&mut self, position: i64) {
        let page = page_of(position);
        if self.pages.is_empty() {
            self.first = page;
        }
        while page < self.first {
            self.pages.push_front(None);
            self.first -= 1;
        }
        let index = self.index(position);
        if index >= self.pages.len() {
            self.pages.resize_with(index + 1, || None);
        }
        self.used += 1;
        self.pages[index] = Some(
            self.spare
                .pop()
                .unwrap_or_else(|| Box::new([const { None }; PAGE])),
        );
    }

    /// The first position in `from..=last` which holds a locus.
    pub(super) fn next_occupied(&self, from: i64, last: i64) -> Option<i64> {
        if self.pages.is_empty() {
            return None;
        }
        let mut position = from.max(self.first << PAGE_BITS);
        while position <= last {
            let slot = slot_of(position);
            let page = self.pages.get(self.index(position))?;
            if let Some(page) = page {
                if let Some(step) = page[slot..].iter().position(Option::is_some) {
                    let found = position + step as i64;
                    return (found <= last).then_some(found);
                }
            }
            position += (PAGE - slot) as i64;
        }
        None
    }

    /// Give up the pages before `position`, which hold no locus any more.
    pub(super) fn forget_before(&mut self, position: i64) {
        while !self.pages.is_empty() && self.first < page_of(position) {
            self.forget_page();
        }
    }

    /// Give up all pages. They hold no locus any more.
    pub(super) fn clear(&mut self) {
        while !self.pages.is_empty() {
            self.forget_page();
        }
    }

    fn forget_page(&mut self) {
        if let Some(page) = self.pages.pop_front().flatten() {
            debug_assert!(page.iter().all(Option::is_none));
            self.spare.push(page);
            self.used -= 1;
        }
        self.first += 1;
    }
}
