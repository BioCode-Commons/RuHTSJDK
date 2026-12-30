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

// Signed arithmetic with overflow checks and cancellation before multiplication.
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
        Self::checkBinomial(n, k)?;
        if n == k || k == 0 {
            return Ok(1);
        }
        if k == 1 || k == n - 1 {
            return Ok(n.into());
        }
        // A negative k reaching Java's product loop has no factors.
        if k < 0 {
            return Ok(1);
        }
        let k = k.min(n - k);
        // Even at i32::MAX both factors fit in a signed 64-bit product.
        if k == 2 {
            return Ok(i64::from(n) * i64::from(n - 1) / 2);
        }
        let mut result = 1i64;
        for j in 1..=k {
            let i = n - k + j;
            // Divide directly if the intermediate product fits. Up to
            // n=61 it always fits. Beyond that, cancel before multiplying
            // when only the quotient may be representable.
            if let Some(product) = result.checked_mul(i64::from(i)) {
                result = product / i64::from(j);
            } else {
                let d = Self::gcd(i, j).map_err(|_| BinomialCoefficientError::Arithmetic)?;
                result = Self::mulAndCheck(result / i64::from(j / d), i64::from(i / d))?;
            }
        }
        Ok(result)
    }

    fn checkBinomial(n: i32, k: i32) -> Result<(), BinomialCoefficientError> {
        if n < k {
            return Err(BinomialCoefficientError::IllegalArgument(format!("The first value ({n}) must not be exceeded by the second value ({k}) in a binomial coefficient")));
        }
        if n < 0 {
            return Err(BinomialCoefficientError::IllegalArgument(format!(
                "The first value ({n}) in a binomial coefficient must not be negative."
            )));
        }
        Ok(())
    }

    // Only the private signed helper can encounter a gcd of 2^31.
    // Keep its diagnostic separate from a bare multiplication overflow.
    fn gcd(p: i32, q: i32) -> Result<i32, String> {
        let (a, b) = (p.unsigned_abs(), q.unsigned_abs());
        let (large, small) = (a.max(b), a.min(b));
        if large > i32::MAX as u32 {
            if small == 0 || small == large {
                return Err(format!("overflow: gcd({p}, {q}) is 2^31"));
            }
            return Ok(Self::gcdPositive(small as i32, (large % small) as i32));
        }
        Ok(Self::gcdPositive(a as i32, b as i32))
    }

    fn gcdPositive(mut a: i32, mut b: i32) -> i32 {
        debug_assert!(a >= 0 && b >= 0);
        if a == 0 || b == 0 {
            return a | b;
        }
        let shift = (a | b).trailing_zeros();
        a >>= a.trailing_zeros();
        b >>= b.trailing_zeros();
        while a != b {
            let delta = a.abs_diff(b);
            b = a.min(b);
            a = (delta >> delta.trailing_zeros()) as i32;
        }
        a << shift
    }

    fn mulAndCheck(a: i64, b: i64) -> Result<i64, BinomialCoefficientError> {
        a.checked_mul(b).ok_or(BinomialCoefficientError::Arithmetic)
    }
}
