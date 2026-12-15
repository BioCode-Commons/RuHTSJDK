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

//! Online sample statistics from HTSJDK's MathUtils.RunningStat.
#![allow(non_snake_case)]

#[derive(Default, Debug, Clone, Copy)]
pub struct MathUtils;

impl MathUtils {
    pub const fn new() -> Self {
        Self
    }
    pub const fn runningStat() -> RunningStat {
        RunningStat::new()
    }
}

/// Welford's one-pass mean and sum of squared deviations.
#[derive(Default, Debug, Clone, Copy)]
pub struct RunningStat {
    count: i64,
    mean: f64,
    sum_squares: f64,
}

impl RunningStat {
    pub const fn new() -> Self {
        Self {
            count: 0,
            mean: 0.0,
            sum_squares: 0.0,
        }
    }

    pub fn push(&mut self, x: f64) {
        self.count = self.count.wrapping_add(1);
        if self.count == 1 {
            self.mean = x;
            self.sum_squares = 0.0;
        } else {
            let delta = x - self.mean;
            self.mean += delta / self.count as f64;
            self.sum_squares += delta * (x - self.mean);
        }
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }
    pub const fn numDataValues(&self) -> i64 {
        self.count
    }
    pub fn mean(&self) -> f64 {
        if self.count > 0 {
            self.mean
        } else {
            0.0
        }
    }
    pub fn variance(&self) -> f64 {
        if self.count > 1 {
            self.sum_squares / (self.count - 1) as f64
        } else {
            0.0
        }
    }
    pub fn standardDeviation(&self) -> f64 {
        self.variance().sqrt()
    }
}
