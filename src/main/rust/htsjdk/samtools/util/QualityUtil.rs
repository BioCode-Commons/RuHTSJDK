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

//! HTSJDK PHRED transformations and left-to-right error accumulation.
#![allow(non_snake_case)]
use java_behavior::math;
use std::sync::LazyLock;

/// The two arrays used by sumOfErrorProbabilities on a SAM record.
pub trait QualityRecord {
    fn getReadBases(&self) -> &[u8];
    fn getBaseQualities(&self) -> &[u8];
}

#[derive(Default)]
pub struct QualityUtil;
impl QualityUtil {
    pub const fn new() -> Self {
        Self
    }
    pub fn getErrorProbabilityFromPhredScore(score: i32) -> Result<f64, String> {
        static PROBABILITIES: LazyLock<[f64; 101]> =
            LazyLock::new(|| std::array::from_fn(|i| 1.0 / math::pow(10.0, i as f64 / 10.0)));
        PROBABILITIES
            .get(score as usize)
            .copied()
            .ok_or_else(|| format!("Index {score} out of bounds for length 101"))
    }
    pub fn getPhredScoreFromErrorProbability(probability: f64) -> i32 {
        // Math.round(double) rounds ties toward positive infinity and returns a
        // long. The subsequent narrowing conversion keeps only the low 32 bits.
        let x = -10.0 * math::log10(probability);
        let floor = x.floor();
        let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
        rounded as i64 as i32
    }
    pub fn getPhredScoreFromObsAndErrors(observations: f64, errors: f64) -> i32 {
        Self::getPhredScoreFromErrorProbability(errors / observations)
    }
    pub fn sumOfErrorProbabilities(record: &impl QualityRecord) -> Result<f64, String> {
        let bases = record.getReadBases();
        let qualities = record.getBaseQualities();
        let mut sum = 0.0;
        for (i, &b) in bases.iter().enumerate() {
            if matches!(b, b'N' | b'n' | b'.') {
                sum += 1.0;
            } else {
                let q = *qualities.get(i).ok_or_else(|| {
                    format!("Index {i} out of bounds for length {}", qualities.len())
                })?;
                sum += Self::getErrorProbabilityFromPhredScore(i32::from(q as i8))?;
            }
        }
        Ok(sum)
    }
}
