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

//! Cursor over alignments that are not marked secondary.
#![allow(non_snake_case)]

use super::{
    util::{IteratorError, PeekIterator},
    SAMRecord,
};
use std::borrow::Borrow;

pub struct SecondaryAlignmentSkippingIterator<I: Iterator> {
    it: PeekIterator<I>,
    skip_supplementary: bool,
}
impl<I> SecondaryAlignmentSkippingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    pub fn new(source: I) -> Self {
        Self::withPolicy(source, false)
    }
    pub(super) fn withPolicy(source: I, skip_supplementary: bool) -> Self {
        let mut cursor = Self {
            it: PeekIterator::new(source),
            skip_supplementary,
        };
        cursor.skip();
        cursor
    }
    fn skip(&mut self) {
        while self.it.hasNext() {
            let Ok(item) = self.it.peek() else {
                break;
            };
            let r = Borrow::<SAMRecord>::borrow(item);
            if !(r.isSecondaryAlignment()
                || self.skip_supplementary && r.getSupplementaryAlignmentFlag())
            {
                break;
            }
            self.it.next();
        }
    }
    pub fn hasCurrent(&mut self) -> bool {
        self.it.hasNext()
    }
    pub fn getCurrent(&mut self) -> Result<&SAMRecord, IteratorError> {
        self.it.peek().map(Borrow::<SAMRecord>::borrow)
    }
    pub fn advance(&mut self) -> Result<bool, IteratorError> {
        self.it.nextOrError()?;
        self.skip();
        Ok(self.hasCurrent())
    }
}
