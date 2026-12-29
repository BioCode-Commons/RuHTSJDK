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

//! In-place quality conversion, preserving Java's signed byte indexing.
#![allow(non_snake_case)]
use java_behavior::math;
use std::sync::LazyLock;

pub struct SolexaQualityConverter {
    table: [u8; 256],
}
impl SolexaQualityConverter {
    pub const SOLEXA_ADDEND: i32 = 64;
    pub const PHRED_ADDEND: i32 = 33;
    pub const ILLUMINA_TO_PHRED_SUBTRAHEND: i32 = Self::SOLEXA_ADDEND - Self::PHRED_ADDEND;

    pub fn getSingleton() -> &'static Self {
        static INSTANCE: LazyLock<SolexaQualityConverter> =
            LazyLock::new(|| SolexaQualityConverter {
                table: std::array::from_fn(|i| {
                    let score = i as i32 - SolexaQualityConverter::SOLEXA_ADDEND;
                    if score < 0 {
                        return 0;
                    }
                    let odds = math::pow(10.0, f64::from(score) / 10.0);
                    (10.0 * math::log10(1.0 + odds)).round() as u8
                }),
            });
        &INSTANCE
    }
    pub fn solexaCharToPhredBinary(&self, ch: u8) -> Result<u8, String> {
        if ch > 127 {
            return Err(format!("Index {} out of bounds for length 256", ch as i8));
        }
        Ok(self.table[usize::from(ch)])
    }
    pub fn getSolexaToPhredConversionTable(&self) -> &[u8; 256] {
        &self.table
    }
    pub fn convertSolexaQualityCharsToPhredBinary(
        &self,
        qualities: &mut [u8],
    ) -> Result<(), String> {
        for ch in qualities {
            *ch = self.solexaCharToPhredBinary(*ch)?
        }
        Ok(())
    }
    pub fn convertSolexaQualityCharsToPhredChars(
        &self,
        qualities: &mut [u8],
    ) -> Result<(), String> {
        for ch in qualities {
            *ch = self
                .solexaCharToPhredBinary(*ch)?
                .wrapping_add(Self::PHRED_ADDEND as u8)
        }
        Ok(())
    }
    /// Java convertSolexa_1_3_QualityCharsToPhredBinary(byte[]).
    pub fn convertSolexa_1_3_QualityCharsToPhredBinary(&self, qualities: &mut [u8]) {
        for ch in qualities {
            *ch = ch.wrapping_sub(Self::SOLEXA_ADDEND as u8)
        }
    }
    /// Java convertSolexa_1_3_QualityCharsToPhredBinary(int, int, byte[]).
    /// An out-of-bounds index leaves earlier decoded values in the buffer.
    pub fn convertSolexa_1_3_QualityCharsToPhredBinaryRange(
        &self,
        offset: i32,
        length: i32,
        qualities: &mut [u8],
    ) -> Result<(), String> {
        let size = qualities.len();
        for i in offset..offset.wrapping_add(length) {
            let ch = qualities
                .get_mut(i as usize)
                .ok_or_else(|| format!("Index {i} out of bounds for length {size}"))?;
            *ch = ch.wrapping_sub(Self::SOLEXA_ADDEND as u8);
        }
        Ok(())
    }
}
