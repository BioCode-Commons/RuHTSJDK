/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! A contiguous byte range or a pair of virtual file offsets.
#![allow(non_snake_case)]

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Block {
    start_position: i64,
    size: i64,
}

impl Block {
    pub const fn new(start_position: i64, size: i64) -> Self {
        Self {
            start_position,
            size,
        }
    }

    pub const fn getStartPosition(&self) -> i64 {
        self.start_position
    }

    pub const fn getEndPosition(&self) -> i64 {
        self.start_position.wrapping_add(self.size)
    }

    /// Update the size only after validating the new endpoint.
    pub fn setEndPosition(&mut self, end_position: i64) -> Result<(), String> {
        if end_position < self.start_position {
            return Err(format!("Attempting to set block end position to {end_position} which is before the start of {}",self.start_position));
        }
        self.size = end_position.wrapping_sub(self.start_position);
        Ok(())
    }

    /// A virtual offset difference need not be a physical byte count.
    pub const fn getSize(&self) -> i64 {
        self.size
    }

    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        Some(self) == other.into()
    }

    pub fn hashCode(&self) -> i32 {
        [self.start_position, self.size]
            .into_iter()
            .fold(1i32, |h, n| {
                h.wrapping_mul(31).wrapping_add((n ^ (n >> 32)) as i32)
            })
    }
}
