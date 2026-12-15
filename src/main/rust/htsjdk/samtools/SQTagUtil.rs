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

//! Compatibility with the deprecated SQ tag's packed two-bit base and
//! six-bit probability difference.
#![allow(non_snake_case, non_camel_case_types)]

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum SQBase {
    SQ_A,
    SQ_C,
    SQ_G,
    SQ_T,
}
impl SQBase {
    pub const fn values() -> &'static [Self] {
        &[Self::SQ_A, Self::SQ_C, Self::SQ_G, Self::SQ_T]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        ["SQ_A", "SQ_C", "SQ_G", "SQ_T"][self as usize]
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|x| x.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.SQTagUtil.SQBase.{name}"))
    }
    pub const fn getBase(self) -> char {
        ['A', 'C', 'G', 'T'][self as usize]
    }
}
impl std::fmt::Display for SQBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}
impl From<SQBase> for i32 {
    fn from(base: SQBase) -> Self {
        base.ordinal()
    }
}

pub struct SQTagUtil;
impl SQTagUtil {
    pub const MAX_QUALITY: i8 = 0x3f;
    pub fn sqScaledProbabilityRatio(second: f64, third: f64) -> Result<i8, String> {
        if second >= 1.0 || third <= 0.0 || third > second {
            return Err(format!(
                "Likelihoods out of range.  second best: {}; third best: {}",
                decimal(second),
                decimal(third)
            ));
        }
        Ok(
            ((-10.0 * (third / second).log10()).round() as i64).min(i64::from(Self::MAX_QUALITY))
                as i8,
        )
    }
    pub fn baseAndProbDiffToSqValue(base: impl Into<i32>, prob_ratio: i8) -> i8 {
        ((base.into() << 6) | i32::from(prob_ratio.min(Self::MAX_QUALITY))) as i8
    }
    pub fn sqValueToProbRatio(value: i8) -> i8 {
        value & Self::MAX_QUALITY
    }
    pub fn sqValueToBase(value: i8) -> SQBase {
        SQBase::values()[Self::sqValueToBaseOrdinal(value) as usize]
    }
    pub fn sqValueToBaseOrdinal(value: i8) -> i32 {
        i32::from((value as u8) >> 6)
    }
    pub fn reverseComplementSqArray(values: &mut [u8]) {
        values.reverse();
        for value in values {
            *value ^= 0xc0;
        }
    }
}

fn decimal(value: f64) -> String {
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .to_owned();
    }
    if value.is_nan() || value == 0.0 || (1e-3..1e7).contains(&value.abs()) {
        return format!("{value:?}");
    }
    let text = format!("{value:e}");
    if let Some((sig, exp)) = text.split_once('e') {
        return format!("{sig}{}E{exp}", if sig.contains('.') { "" } else { ".0" });
    }
    text
}
