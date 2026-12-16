/*
 * Copyright (c) 2012 The Broad Institute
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

//! Collection operations and log-likelihood normalization for variant records.
#![allow(non_snake_case)]

use std::{
    borrow::Cow,
    fmt::{self, Display, Write},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GeneralUtilsError {
    IllegalArgument,
    IndexOutOfBounds { index: i32, length: usize },
}
impl GeneralUtilsError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument => "java.lang.IllegalArgumentException",
            Self::IndexOutOfBounds { .. } => "java.lang.ArrayIndexOutOfBoundsException",
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
}
impl Display for GeneralUtilsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IllegalArgument => f.write_str("Array cannot be null!"),
            Self::IndexOutOfBounds { index, length } => {
                write!(f, "Index {index} out of bounds for length {length}")
            }
        }
    }
}
impl std::error::Error for GeneralUtilsError {}

#[derive(Default)]
pub struct GeneralUtils;
impl GeneralUtils {
    pub const DEBUG_MODE_ENABLED: bool = false;
    pub const LOG10_P_OF_ZERO: f64 = -1000000.0;
    pub const fn new() -> Self {
        Self
    }
    pub fn join<T: Display>(separator: &str, objects: impl IntoIterator<Item = T>) -> String {
        let mut iter = objects.into_iter();
        let Some(first) = iter.next() else {
            return String::new();
        };
        let mut result = first.to_string();
        for obj in iter {
            result.push_str(separator);
            write!(result, "{obj}").expect("writing to a String");
        }
        result
    }

    pub fn normalizeFromLog10(array: &[f64]) -> Result<Vec<f64>, GeneralUtilsError> {
        Self::normalizeFromLog10WithOutput(array, false)
    }
    /// Normalization with the optional final conversion to base-10 logarithms.
    pub fn normalizeFromLog10WithOutput(
        array: &[f64],
        takeLog10OfOutput: bool,
    ) -> Result<Vec<f64>, GeneralUtilsError> {
        let max_value = Self::arrayMax(array)?;
        let mut normalized = Vec::with_capacity(array.len());
        // Keep the original summation order. The platform log10 and pow
        // can differ by one ULP from the reference even for short vectors.
        let mut sum = 0.0;
        for &log in array {
            let exponent = log - max_value;
            // pxfm 0.1.30 loses the scale when the result is subnormal.
            // Use the platform power function below the binary64 normal
            // range. Preserve zeros from underflow for the log fallback.
            let value = if exponent < -307.652_655_568_588_8 {
                10.0_f64.powf(exponent)
            } else {
                pxfm::f_exp10(exponent)
            };
            normalized.push(value);
            sum += value;
        }
        for (probability, &log) in normalized.iter_mut().zip(array) {
            *probability /= sum;
            if takeLog10OfOutput {
                *probability = pxfm::f_log10(*probability);
                if *probability < Self::LOG10_P_OF_ZERO || probability.is_infinite() {
                    *probability = log - max_value;
                }
            }
        }
        Ok(normalized)
    }
    /// The three-argument overload mutates and returns its input only when
    /// keepInLogSpace is true. In that mode takeLog10OfOutput is ignored.
    pub fn normalizeFromLog10WithOptions(
        array: &mut [f64],
        takeLog10OfOutput: bool,
        keepInLogSpace: bool,
    ) -> Result<Cow<'_, [f64]>, GeneralUtilsError> {
        if keepInLogSpace {
            let max_value = Self::arrayMax(array)?;
            for x in array.iter_mut() {
                *x -= max_value;
            }
            Ok(Cow::Borrowed(array))
        } else {
            Self::normalizeFromLog10WithOutput(array, takeLog10OfOutput).map(Cow::Owned)
        }
    }
    pub fn arrayMax(array: &[f64]) -> Result<f64, GeneralUtilsError> {
        Ok(array[Self::maxElementIndex(array)? as usize])
    }
    pub fn maxElementIndex(array: &[f64]) -> Result<i32, GeneralUtilsError> {
        Self::maxElementIndexUntil(array, array.len() as i32)
    }
    /// The end index is exclusive. Zero and negative bounds retain index 0.
    pub fn maxElementIndexUntil(array: &[f64], endIndex: i32) -> Result<i32, GeneralUtilsError> {
        if array.is_empty() {
            return Err(GeneralUtilsError::IllegalArgument);
        }
        let end = endIndex.max(0) as usize;
        if end > array.len() {
            return Err(GeneralUtilsError::IndexOutOfBounds {
                index: array.len() as i32,
                length: array.len(),
            });
        }
        let mut best = 0;
        for i in 1..end {
            if array[i] > array[best] {
                best = i;
            }
        }
        Ok(best as i32)
    }
    pub fn cons<T: Clone>(element: T, list: Option<&[T]>) -> Vec<T> {
        let rest = list.unwrap_or_default();
        let mut result = Vec::with_capacity(rest.len() + 1);
        result.push(element);
        result.extend_from_slice(rest);
        result
    }
    /// The first element varies fastest. Equal input items retain their
    /// multiplicity, and exclusion of a previous item is by equality.
    pub fn makePermutations<T: Clone + PartialEq>(
        objects: &[T],
        n: i32,
        withReplacement: bool,
    ) -> Vec<Vec<T>> {
        if n <= 0 || objects.is_empty() || (!withReplacement && n as usize > objects.len()) {
            return Vec::new();
        }
        let mut combinations: Vec<Vec<T>> = objects.iter().cloned().map(|v| vec![v]).collect();
        for _ in 1..n {
            let mut next = Vec::new();
            for tail in &combinations {
                for item in objects {
                    if withReplacement || !tail.contains(item) {
                        next.push(Self::cons(item.clone(), Some(tail)));
                    }
                }
            }
            if next.is_empty() {
                return next;
            }
            combinations = next;
        }
        combinations
    }
    pub fn compareDoubles(a: f64, b: f64) -> i8 {
        Self::compareDoublesWithEpsilon(a, b, 1e-6)
    }
    pub fn compareDoublesWithEpsilon(a: f64, b: f64, epsilon: f64) -> i8 {
        if (a - b).abs() < epsilon {
            0
        } else if a > b {
            -1
        } else {
            1
        }
    }
    pub fn reverse<T: Clone>(list: &[T]) -> Vec<T> {
        list.iter().rev().cloned().collect()
    }
}
