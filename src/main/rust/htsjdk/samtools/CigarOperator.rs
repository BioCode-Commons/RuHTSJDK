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

//! SAM CIGAR symbols in BAM opcode order.
#![allow(non_snake_case)]

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CigarOperator {
    M,
    I,
    D,
    N,
    S,
    H,
    P,
    EQ,
    X,
}

impl CigarOperator {
    pub const MATCH_OR_MISMATCH: Self = Self::M;
    pub const INSERTION: Self = Self::I;
    pub const DELETION: Self = Self::D;
    pub const SKIPPED_REGION: Self = Self::N;
    pub const SOFT_CLIP: Self = Self::S;
    pub const HARD_CLIP: Self = Self::H;
    pub const PADDING: Self = Self::P;
    const SYMBOLS: &'static [u8; 9] = b"MIDNSHP=X";

    pub const fn values() -> [Self; 9] {
        use CigarOperator::*;
        [M, I, D, N, S, H, P, EQ, X]
    }

    pub const fn consumesReadBases(self) -> bool {
        self.isAlignment() || matches!(self, Self::I | Self::S)
    }

    pub const fn consumesReferenceBases(self) -> bool {
        self.isAlignment() || matches!(self, Self::D | Self::N)
    }

    /// Java `characterToEnum(int)`. Reject out-of-range values without truncation.
    pub fn characterToEnum(b: i32) -> Result<Self, String> {
        Self::SYMBOLS
            .iter()
            .position(|&c| i32::from(c) == b)
            .map(|index| Self::values()[index])
            .ok_or_else(|| format!("Unrecognized CigarOperator: {b}"))
    }

    pub fn binaryToEnum(i: i32) -> Result<Self, String> {
        Self::values()
            .get(i as usize)
            .copied()
            .ok_or_else(|| format!("Unrecognized CigarOperator: {i}"))
    }

    pub const fn enumToBinary(self) -> i32 {
        self as i32
    }
    pub const fn enumToCharacter(self) -> u8 {
        Self::SYMBOLS[self as usize]
    }
    pub const fn isClipping(self) -> bool {
        matches!(self, Self::S | Self::H)
    }
    pub const fn isIndel(self) -> bool {
        matches!(self, Self::I | Self::D)
    }
    pub const fn isIndelOrSkippedRegion(self) -> bool {
        self.isIndel() || matches!(self, Self::N)
    }
    pub const fn isAlignment(self) -> bool {
        matches!(self, Self::M | Self::X | Self::EQ)
    }
    pub const fn isPadding(self) -> bool {
        matches!(self, Self::P)
    }

    pub fn toString(self) -> String {
        self.to_string()
    }
}

impl fmt::Display for CigarOperator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", char::from(self.enumToCharacter()))
    }
}
