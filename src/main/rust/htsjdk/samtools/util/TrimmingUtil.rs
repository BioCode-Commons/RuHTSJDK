/*
 * The MIT License
 *
 * Copyright (c) 2016 Tim Fennell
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

//! Phred-style quality trimming on signed Java byte scores.
#![allow(non_snake_case)]

#[derive(Clone, Copy, Debug, Default)]
pub struct TrimmingUtil;

impl TrimmingUtil {
    pub const fn new() -> Self {
        Self
    }

    /// Return the first zero-based position to clip, or the length if no
    /// clipping is needed. A nonpositive threshold always returns zero.
    pub fn findQualityTrimPoint(quals: &[u8], trim_qual: i32) -> i32 {
        if trim_qual < 1 {
            return 0;
        }
        let mut trim_point = quals.len() as i32;
        let mut best = 0;
        let mut score = 0_i32;
        for (i, &quality) in quals.iter().enumerate().rev() {
            score = score.wrapping_add(trim_qual.wrapping_sub(i32::from(quality as i8)));
            if score < 0 {
                break;
            }
            if score > best {
                best = score;
                trim_point = i as i32;
            }
        }
        trim_point
    }
}
