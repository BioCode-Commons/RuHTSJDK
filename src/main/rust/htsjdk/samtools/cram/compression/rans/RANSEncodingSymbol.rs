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

//! Reciprocal division coefficients and backward renormalization for
//! one symbol in either rANS codec.
#![allow(non_snake_case)]
use crate::htsjdk::samtools::cram::thrown;
use std::io::{self, ErrorKind};

#[derive(Default, Clone, Copy, Debug)]
pub struct RANSEncodingSymbol {
    pub(super) xMax: i64,
    pub(super) rcpFreq: i32,
    pub(super) bias: i32,
    pub(super) cmplFreq: i32,
    pub(super) rcpShift: i32,
}

impl RANSEncodingSymbol {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn set(&mut self, start: i32, freq: i32, scale_bits: i32) {
        let scale = 1i32.wrapping_shl(scale_bits as u32);
        self.xMax = 1i64
            .wrapping_shl(31i32.wrapping_sub(scale_bits) as u32)
            .wrapping_mul(i64::from(freq));
        self.cmplFreq = scale.wrapping_sub(freq);
        if freq < 2 {
            self.rcpFreq = -1;
            self.rcpShift = 32;
            self.bias = start.wrapping_add(scale).wrapping_sub(1);
        } else {
            let shift = 32 - (freq - 1).leading_zeros();
            let divisor = i64::from(freq);
            self.rcpFreq = (((1i64 << (shift + 31)) + divisor - 1) / divisor) as i32;
            self.rcpShift = shift as i32 + 31;
            self.bias = start;
        }
    }
    #[inline]
    pub fn putSymbolNx16(&self, r: i64, out: &mut [u8], pos: &mut i32) -> io::Result<i64> {
        self.put::<2>(r, out, pos)
    }
    pub fn putSymbol4x8(&self, r: i64, out: &mut [u8], pos: &mut i32) -> io::Result<i64> {
        self.put::<1>(r, out, pos)
    }
    #[inline]
    fn put<const WIDTH: usize>(
        &self,
        mut r: i64,
        out: &mut [u8],
        position: &mut i32,
    ) -> io::Result<i64> {
        let mut pos = *position;
        let size = out.len();
        // A failed write may have modified a suffix. The caller's position
        // is updated only after all the required bytes were written.
        for _ in 0..2 {
            if r < self.xMax {
                break;
            }
            for index in (0..WIDTH).rev() {
                pos = pos.wrapping_sub(1);
                let slot = out.get_mut(pos as usize).ok_or_else(|| {
                    thrown::array_index(
                        ErrorKind::WriteZero,
                        format!("Index {pos} out of bounds for length {size}"),
                    )
                })?;
                *slot = (r >> (index * 8)) as u8;
            }
            r >>= WIDTH * 8;
        }
        *position = pos;
        let q = r.wrapping_mul(i64::from(self.rcpFreq as u32)) >> self.rcpShift;
        Ok(r.wrapping_add(i64::from(self.bias))
            .wrapping_add(q.wrapping_mul(i64::from(self.cmplFreq))))
    }
}
