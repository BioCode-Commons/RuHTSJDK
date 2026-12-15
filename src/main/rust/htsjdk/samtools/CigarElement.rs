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

//! A nonnegative run length and a single CIGAR operator.
#![allow(non_snake_case)]

use super::CigarOperator;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CigarElement {
    length: i32,
    operator: CigarOperator,
}

impl CigarElement {
    /// The constructor permits a zero length. Cigar validation reports it separately.
    pub fn new(length: i32, operator: CigarOperator) -> Result<Self, String> {
        if length < 0 {
            return Err(format!("Cigar element being constructed with negative length: {length} and operation: {operator:?}"));
        }
        Ok(Self { length, operator })
    }

    pub const fn getLength(self) -> i32 {
        self.length
    }
    pub const fn getOperator(self) -> CigarOperator {
        self.operator
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    /// Java uses an identity hash for each enum singleton. Callers retaining
    /// those nine values can reproduce the originating JVM's exact result.
    pub fn hashCodeWithOperatorHashes(self, hashes: &[i32; 9]) -> i32 {
        self.length
            .wrapping_mul(31)
            .wrapping_add(hashes[self.operator as usize])
    }

    /// Stable native value using the operator ordinal for enum identity.
    pub fn hashCode(self) -> i32 {
        self.hashCodeWithOperatorHashes(&[0, 1, 2, 3, 4, 5, 6, 7, 8])
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for CigarElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.length, self.operator)
    }
}
