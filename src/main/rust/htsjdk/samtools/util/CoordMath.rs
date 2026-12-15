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
//! One-based, inclusive coordinate arithmetic from HTSJDK 5.0.0.
//! All operations preserve Java's signed 32-bit wraparound in every build.
#![allow(non_snake_case)]

/// Static methods of `htsjdk.samtools.util.CoordMath`.
#[derive(Default)]
pub struct CoordMath;

impl CoordMath {
    /// Corresponds to the implicit public `CoordMath()` constructor.
    pub fn new() -> Self {
        Self
    }

    /// Inclusive length. The interval `[start, start - 1]` has length zero.
    pub fn getLength(start: i32, end: i32) -> i32 {
        end.wrapping_sub(start).wrapping_add(1)
    }

    /// First position of an interval with the given inclusive end and length.
    pub fn getStart(end: i32, length: i32) -> i32 {
        end.wrapping_sub(length).wrapping_add(1)
    }

    /// Last position of an interval with the given inclusive start and length.
    pub fn getEnd(start: i32, length: i32) -> i32 {
        start.wrapping_add(length).wrapping_sub(1)
    }

    /// Test either endpoint of the second range, then containment of the first.
    /// This order of comparisons preserves HTSJDK's behavior for reversed ranges.
    pub fn overlaps(start: i32, end: i32, start2: i32, end2: i32) -> bool {
        (start <= start2 && start2 <= end)
            || (start <= end2 && end2 <= end)
            || Self::encloses(start2, end2, start, end)
    }

    /// Whether the outer boundaries enclose the inner boundaries.
    pub fn encloses(outer_start: i32, outer_end: i32, inner_start: i32, inner_end: i32) -> bool {
        inner_start >= outer_start && inner_end <= outer_end
    }

    /// Inclusive intersection length. Disjoint ranges may return a negative value.
    pub fn getOverlap(start: i32, end: i32, start2: i32, end2: i32) -> i32 {
        Self::getLength(start.max(start2), end.min(end2))
    }

    /// Convert a zero-based position to a one-based read cycle in strand order.
    pub fn getCycle(is_negative_strand: bool, read_length: i32, read_base_index: i32) -> i32 {
        if is_negative_strand {
            read_length.wrapping_sub(read_base_index)
        } else {
            read_base_index.wrapping_add(1)
        }
    }
}
