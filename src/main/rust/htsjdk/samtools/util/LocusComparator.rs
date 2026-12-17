/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! HTSJDK 5.0.0 ordering by sequence index and then position.
#![allow(non_snake_case)]

use super::Locus;

#[derive(Clone, Copy, Debug, Default)]
pub struct LocusComparator;

impl LocusComparator {
    /// Upstream class metadata.
    #[allow(non_upper_case_globals)]
    pub const serialVersionUID: i64 = 1;

    /// The implicit Java `LocusComparator()` constructor.
    pub const fn new() -> Self {
        Self
    }

    /// Return the signed difference, including Java integer wraparound.
    #[inline]
    pub fn compare(&self, lhs: &dyn Locus, rhs: &dyn Locus) -> i32 {
        let difference = lhs.getSequenceIndex().wrapping_sub(rhs.getSequenceIndex());
        if difference == 0 {
            lhs.getPosition().wrapping_sub(rhs.getPosition())
        } else {
            difference
        }
    }
}
