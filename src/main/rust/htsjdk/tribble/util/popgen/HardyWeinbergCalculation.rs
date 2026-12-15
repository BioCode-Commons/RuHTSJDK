/*
 * Copyright (c) 2009 The Broad Institute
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
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */

/*
 * The Broad Institute
 * SOFTWARE COPYRIGHT NOTICE AGREEMENT
 * This software and its documentation are copyright 2004 by the
 * Broad Institute/Massachusetts Institute of Technology. All rights are reserved.
 *
 * This software is supplied without any warranty or guaranteed support whatsoever. Neither
 * the Broad Institute nor MIT can be responsible for its use, misuse, or functionality.
 */

//! Two-sided exact Hardy-Weinberg calculation from HTSJDK.
//! Original calculation (c) 2003 Jan Wigginton, Goncalo Abecasis (goncalo@umich.edu).
#![allow(non_snake_case)]

use std::fmt;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum HardyWeinbergError {
    ArithmeticException,
    NegativeArraySizeException(i32),
    ArrayIndexOutOfBoundsException { index: i32, length: i32 },
}

impl HardyWeinbergError {
    pub const fn getClassName(&self) -> &'static str {
        match self {
            Self::ArithmeticException => "java.lang.ArithmeticException",
            Self::NegativeArraySizeException(_) => "java.lang.NegativeArraySizeException",
            Self::ArrayIndexOutOfBoundsException { .. } => {
                "java.lang.ArrayIndexOutOfBoundsException"
            }
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for HardyWeinbergError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ArithmeticException => f.write_str("/ by zero"),
            Self::NegativeArraySizeException(n) => write!(f, "{n}"),
            Self::ArrayIndexOutOfBoundsException { index, length } => {
                write!(f, "Index {index} out of bounds for length {length}")
            }
        }
    }
}
impl std::error::Error for HardyWeinbergError {}

pub struct HardyWeinbergCalculation;

impl HardyWeinbergCalculation {
    /// Compute the two-sided probability from the counts of the two
    /// homozygotes and the heterozygote. The upstream invalid-count sentinel
    /// is -1.0. Java arithmetic and index exceptions are returned as errors.
    pub fn hwCalculate(obsAA: i32, obsAB: i32, obsBB: i32) -> Result<f64, HardyWeinbergError> {
        use HardyWeinbergError::*;
        let diplotypes = obsAA.wrapping_add(obsAB).wrapping_add(obsBB);
        let twice = diplotypes.wrapping_mul(2);
        let mut rare = obsAA.wrapping_mul(2).wrapping_add(obsAB);
        if rare > diplotypes {
            rare = twice.wrapping_sub(rare);
        }
        if obsAB > rare {
            return Ok(-1.0);
        }
        let length = rare.wrapping_add(1);
        if length < 0 {
            return Err(NegativeArraySizeException(length));
        }
        if twice == 0 {
            return Err(ArithmeticException);
        }

        // Only the product is widened in HTSJDK. The denominator and
        // subtraction retain the wrapping semantics of Java int.
        let numerator = i64::from(rare) * i64::from(twice.wrapping_sub(rare));
        let mut mid = (numerator / i64::from(twice)) as i32;
        if rare & 1 != mid & 1 {
            mid = mid.wrapping_add(1);
        }
        for index in [mid, obsAB] {
            if index < 0 || index >= length {
                return Err(ArrayIndexOutOfBoundsException { index, length });
            }
        }

        // Adjacent possible heterozygote counts differ by two. Store only
        // that parity and stop a tail once its recurrence underflows to zero.
        // The summation order and separate normalization steps are retained.
        let initial_rare = (rare - mid) / 2;
        let initial_common = diplotypes.wrapping_sub(mid).wrapping_sub(initial_rare);
        let mut probabilities = Vec::new();
        let mut sum = 1.0;
        let mut probability = 1.0;
        let (mut het, mut hom_r, mut hom_c) = (mid, initial_rare, initial_common);
        while het > 1 {
            let h = f64::from(het);
            probability = probability * h * (h - 1.0)
                / (4.0 * (f64::from(hom_r) + 1.0) * (f64::from(hom_c) + 1.0));
            if probability == 0.0 {
                break;
            }
            sum += probability;
            probabilities.push(probability);
            het -= 2;
            hom_r = hom_r.wrapping_add(1);
            hom_c = hom_c.wrapping_add(1);
        }
        let first = het;
        probabilities.reverse();
        probabilities.push(1.0);

        (het, hom_r, hom_c) = (mid, initial_rare, initial_common);
        probability = 1.0;
        while het <= rare - 2 {
            let h = f64::from(het);
            probability =
                probability * 4.0 * f64::from(hom_r) * f64::from(hom_c) / ((h + 2.0) * (h + 1.0));
            if probability == 0.0 {
                break;
            }
            sum += probability;
            probabilities.push(probability);
            het += 2;
            hom_r = hom_r.wrapping_sub(1);
            hom_c = hom_c.wrapping_sub(1);
        }

        if obsAB < first || obsAB > het {
            return Ok(0.0);
        }
        for p in &mut probabilities {
            *p /= sum;
        }
        let observed = ((obsAB - first) / 2) as usize;
        let mut top = probabilities[observed];
        for &p in &probabilities[observed + 1..] {
            top += p;
        }
        let mut other = probabilities[observed];
        for &p in probabilities[..observed].iter().rev() {
            other += p;
        }
        if top > 0.5 && other > 0.5 {
            Ok(1.0)
        } else if top < other {
            Ok(top * 2.0)
        } else {
            Ok(other * 2.0)
        }
    }
}
