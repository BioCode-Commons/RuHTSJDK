/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Decoder parameters for an individual symbol in its context.
#![allow(non_snake_case)]

#[derive(Default, Clone, Copy, Debug)]
pub struct RANSDecodingSymbol {
    pub(super) start: i32,
    pub(super) freq: i32,
}

impl RANSDecodingSymbol {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&mut self, start: i32, freq: i32) {
        self.start = start;
        self.freq = freq;
    }
    /// Update a state before the format-specific renormalization step.
    pub const fn advanceSymbolStep(&self, r: i64, scale_bits: i32) -> i64 {
        let mask = 1i32.wrapping_shl(scale_bits as u32).wrapping_sub(1);
        (self.freq as i64)
            .wrapping_mul(r.wrapping_shr(scale_bits as u32))
            .wrapping_add(r & mask as i64)
            .wrapping_sub(self.start as i64)
    }
}
