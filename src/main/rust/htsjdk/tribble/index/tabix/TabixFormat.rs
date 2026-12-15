/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! Header fields and presets used to index tab-delimited files.
#![allow(non_snake_case)]

/// Column indices start at one. An end column of zero selects the end
/// calculation defined by the format. The meta character is a Java char.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct TabixFormat {
    pub flags: i32,
    pub sequenceColumn: i32,
    pub startPositionColumn: i32,
    pub endPositionColumn: i32,
    pub metaCharacter: u16,
    pub numHeaderLinesToSkip: i32,
}

impl TabixFormat {
    pub const ZERO_BASED: i32 = 0x10000;
    pub const GENERIC_FLAGS: i32 = 0;
    pub const SAM_FLAGS: i32 = 1;
    pub const VCF_FLAGS: i32 = 2;
    pub const UCSC_FLAGS: i32 = Self::GENERIC_FLAGS | Self::ZERO_BASED;

    pub const GFF: Self = Self::withColumns(Self::GENERIC_FLAGS, 1, 4, 5, b'#' as u16, 0);
    pub const BED: Self = Self::withColumns(Self::UCSC_FLAGS, 1, 2, 3, b'#' as u16, 0);
    pub const PSLTBL: Self = Self::withColumns(Self::UCSC_FLAGS, 15, 17, 18, b'#' as u16, 0);
    pub const SAM: Self = Self::withColumns(Self::SAM_FLAGS, 3, 4, 0, b'@' as u16, 0);
    pub const VCF: Self = Self::withColumns(Self::VCF_FLAGS, 1, 2, 0, b'#' as u16, 0);

    pub const fn new() -> Self {
        Self::withColumns(0, 0, 0, 0, 0, 0)
    }

    pub const fn withColumns(
        flags: i32,
        sequence_column: i32,
        start_position_column: i32,
        end_position_column: i32,
        meta_character: u16,
        num_header_lines_to_skip: i32,
    ) -> Self {
        Self {
            flags,
            sequenceColumn: sequence_column,
            startPositionColumn: start_position_column,
            endPositionColumn: end_position_column,
            metaCharacter: meta_character,
            numHeaderLinesToSkip: num_header_lines_to_skip,
        }
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> i32 {
        [
            self.sequenceColumn,
            self.startPositionColumn,
            self.endPositionColumn,
            i32::from(self.metaCharacter),
            self.numHeaderLinesToSkip,
        ]
        .into_iter()
        .fold(self.flags, |h, v| h.wrapping_mul(31).wrapping_add(v))
    }
}
