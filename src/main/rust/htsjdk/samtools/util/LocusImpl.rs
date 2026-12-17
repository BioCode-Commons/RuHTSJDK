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

//! Value carrying a reference index and a position for comparison with other loci.
#![allow(non_snake_case)]

use super::Locus;

#[derive(Clone, Copy, Debug)]
pub struct LocusImpl {
    sequence_index: i32,
    position: i32,
}

impl LocusImpl {
    /// Java `LocusImpl(int sequenceIndex, int position)` stores both values verbatim.
    pub const fn new(sequence_index: i32, position: i32) -> Self {
        Self {
            sequence_index,
            position,
        }
    }

    pub const fn getSequenceIndex(&self) -> i32 {
        self.sequence_index
    }

    /// One-based coordinate on the sequence.
    pub const fn getPosition(&self) -> i32 {
        self.position
    }
}

impl Locus for LocusImpl {
    #[inline]
    fn getSequenceIndex(&self) -> i32 {
        self.sequence_index
    }

    #[inline]
    fn getPosition(&self) -> i32 {
        self.position
    }
}
