// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! A short way for the usual fixed-point texts of the parts B and C (rule C9 in MODEL.md).

use super::shortest::INTEGERS;
use super::sink::ROOM;
use super::text::ascii8;

const POWERS: [f64; 10] = [1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9];
const LIMIT: f64 = 8_796_093_022_208.0; // 2^43
const MARGIN: f64 = 1.0 / 256.0;

/// `x` >= 0 with `n` fraction digits as an integer, if the three HALF modes and the two ways to round (exact value,
/// digits of the text) agree beyond doubt. With v = x * 10^n < 2^43 the text of x and the computed product each differ
/// from the exact product by at most v * 2^-53 < 2^-10, so v decides unless it is within 2^-8 of a half.
#[inline(always)]
pub(crate) fn round(x: f64, n: u32) -> Option<u64> {
    let v = x * *POWERS.get(n as usize)?;
    let shifted = v + INTEGERS;
    if v < LIMIT && (v - (shifted - INTEGERS)).abs() < 0.5 - MARGIN {
        Some(shifted.to_bits() - INTEGERS.to_bits())
    } else {
        None
    }
}

/// How to show the integer `q` < 2^43, a multiple of 10^-fraction.
pub(crate) struct Shape {
    pub fraction: usize,
    /// Fraction digits that stay even if they are zeros.
    pub min_fraction: usize,
    /// Digits before the point, at least one, and with the fraction at most 16.
    pub min_whole: usize,
    /// Commas between groups of three digits.
    pub commas: bool,
    pub always_point: bool,
}

const ZEROS: u128 = 0x3030_3030_3030_3030_3030_3030_3030_3030;

/// Writes the text and returns its length.
#[inline(always)]
pub(crate) fn text(negative: bool, q: u64, shape: &Shape, buf: &mut [u8; ROOM]) -> usize {
    buf[0] = b'-';
    let high = q / 100_000_000;
    let digits = ascii8(high as u32) as u128 | (ascii8((q - high * 100_000_000) as u32) as u128) << 64;
    let zeros = digits ^ ZEROS;
    let lead = (zeros.trailing_zeros() as usize / 8).min(16 - shape.min_whole - shape.fraction);
    let whole = 16 - lead - shape.fraction;
    let mut rest = digits >> (8 * lead);
    let mut p = negative as usize;
    let first = if shape.commas { (whole - 1) % 3 + 1 } else { whole };
    buf[p..p + 16].copy_from_slice(&rest.to_le_bytes());
    p += first;
    rest >>= 8 * first;
    let mut left = whole - first;
    while left > 0 && p < ROOM - 20 {
        buf[p] = b',';
        buf[p + 1..p + 5].copy_from_slice(&(rest as u32).to_le_bytes());
        p += 4;
        rest >>= 24;
        left -= 3;
    }
    let end_zeros = zeros.leading_zeros() as usize / 8;
    let shown = shape.min_fraction.max(shape.fraction.saturating_sub(end_zeros));
    if shown > 0 || shape.always_point {
        buf[p] = b'.';
        buf[p + 1..p + 17].copy_from_slice(&rest.to_le_bytes());
        p += 1 + shown;
    }
    p
}
