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

//! One contiguous alignment of read bases to reference bases in HTSJDK 5.0.0.
#![allow(non_snake_case)]

/// Both positions are one-based. The constructor stores the values verbatim.
#[derive(Debug, Clone, Copy)]
pub struct AlignmentBlock {
    read_start: i32,
    reference_start: i32,
    length: i32,
}

impl AlignmentBlock {
    /// Upstream class metadata. This type has no dependency on Java serialization.
    #[allow(non_upper_case_globals)]
    pub const serialVersionUID: i64 = 1;

    /// Java `AlignmentBlock(int readStart, int referenceStart, int length)`.
    pub const fn new(read_start: i32, reference_start: i32, length: i32) -> Self {
        Self {
            read_start,
            reference_start,
            length,
        }
    }

    pub const fn getReadStart(&self) -> i32 {
        self.read_start
    }

    pub const fn getReferenceStart(&self) -> i32 {
        self.reference_start
    }

    pub const fn getLength(&self) -> i32 {
        self.length
    }
}
