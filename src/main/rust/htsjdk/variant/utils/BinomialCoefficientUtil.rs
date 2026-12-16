/*
 * A modified version of the Apache Math implementation of binomial
 * coefficient calculation
 * Derived from code within the CombinatoricsUtils and FastMath classes
 * within Commons Math3 (https://commons.apache.org/proper/commons-math/)
 *
 * Included here for use in Genotype Likelihoods calculation, instead
 * of adding Commons Math3 as a dependency
 *
 * Commons Math3 is licensed using the Apache License 2.0
 * Full text of this license can be found here:
 * https://www.apache.org/licenses/LICENSE-2.0.txt
 *
 * This product includes software developed at
 * The Apache Software Foundation (http://www.apache.org/).
 *
 * This product includes software developed for Orekit by
 * CS Systèmes d'Information (http://www.c-s.fr/)
 * Copyright 2010-2012 CS Systèmes d'Information
 *
 */

// Native implementation using a widened intermediate for the binomial recurrence.
#![allow(non_snake_case)]
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinomialCoefficientError {
    IllegalArgument(String),
    Arithmetic,
}
impl BinomialCoefficientError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::Arithmetic => "java.lang.ArithmeticException",
        }
    }
    /// HTSJDK raises a bare ArithmeticException on signed 64-bit overflow.
    pub fn getMessage(&self) -> Option<&str> {
        match self {
            Self::IllegalArgument(s) => Some(s),
            Self::Arithmetic => None,
        }
    }
}
impl fmt::Display for BinomialCoefficientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or_else(|| self.className()))
    }
}
impl std::error::Error for BinomialCoefficientError {}

#[derive(Default)]
pub struct BinomialCoefficientUtil;
impl BinomialCoefficientUtil {
    pub const fn new() -> Self {
        Self
    }
    /// Return n choose k, with the same precondition order as HTSJDK.
    pub fn binomialCoefficient(n: i32, k: i32) -> Result<i64, BinomialCoefficientError> {
        if n < k {
            return Err(BinomialCoefficientError::IllegalArgument(format!("The first value ({n}) must not be exceeded by the second value ({k}) in a binomial coefficient")));
        }
        if n < 0 {
            return Err(BinomialCoefficientError::IllegalArgument(format!(
                "The first value ({n}) in a binomial coefficient must not be negative."
            )));
        }
        if n == k || k == 0 {
            return Ok(1);
        }
        if k == 1 || k == n - 1 {
            return Ok(i64::from(n));
        }
        // A negative k that reaches the original product loop has no factors.
        if k < 0 {
            return Ok(1);
        }
        let k = k.min(n - k);
        let mut result = 1_i64;
        for j in 1..=k {
            // At most 63 + 31 significant bits before the exact division.
            let next = i128::from(result) * i128::from(n - k + j) / i128::from(j);
            result = i64::try_from(next).map_err(|_| BinomialCoefficientError::Arithmetic)?;
        }
        Ok(result)
    }
}
