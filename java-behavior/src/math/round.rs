// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! Conversion of wide integers to `f64` with round-to-nearest-even and a rounding test (Ziv's method, rule R3).

const FRAC: u64 = (1 << 52) - 1;

/// Upper 128 bits of the 192-bit product.
#[inline(always)]
pub fn mul_128_64(a: u128, b: u64) -> u128 {
    let lo = (a as u64 as u128) * b as u128;
    let hi = (a >> 64) * b as u128;
    hi + (lo >> 64)
}

/// Rounds `m * 2^top / 2^127`, `m` having its highest bit set, so that the value lies in [2^top, 2^(top+1)).
/// `err` bounds the absolute error of `m`. Returns the bits without sign, or `None` when the error
/// interval contains a rounding boundary.
#[inline(always)]
pub fn round(m: u128, top: i32, err: u128) -> Option<u64> {
    if (-1022..=1022).contains(&top) {
        let rest = m & ((1 << 75) - 1);
        if rest.wrapping_sub((1 << 74) - err) <= 2 * err {
            return None;
        }
        let q = (m >> 75) as u64;
        // adding the significand with its hidden bit raises the exponent field by one; a carry is absorbed as well
        return Some((((top + 1022) as u64) << 52) + q + (rest >> 74) as u64);
    }
    round_edge(m, top, err)
}

/// The same for results that may be subnormal, zero or infinite.
#[cold]
fn round_edge(m: u128, top: i32, err: u128) -> Option<u64> {
    if top > 1023 {
        return Some(0x7ff << 52);
    }
    if top < -1076 {
        return Some(0);
    }
    // number of significand bits that remain: 53 for normal numbers, 0 just below the smallest subnormal
    let keep = if top >= -1022 { 53 } else { 53 - (-1022 - top) };
    if keep < 0 {
        // [2^-1076, 2^-1075): zero, unless the error interval reaches the boundary 2^-1075
        return if m > u128::MAX - err { None } else { Some(0) };
    }
    let shift = 128 - keep as u32;
    let (q, rest) = if keep == 0 { (0, m) } else { ((m >> shift) as u64, m & ((1 << shift) - 1)) };
    let half = 1u128 << (shift - 1);
    if rest.abs_diff(half) <= err {
        return None;
    }
    let q = q + (rest > half) as u64;
    if top >= -1022 {
        Some((((top + 1022) as u64) << 52) + q)
    } else {
        Some(q) // a carry into bit 52 gives the smallest normal number
    }
}

/// Splits a positive finite number: value = sig * 2^(exp-52), sig in [2^52, 2^53).
#[inline(always)]
pub fn split(bits: u64) -> (u64, i32) {
    let e = (bits >> 52) as i32;
    if e != 0 {
        return ((bits & FRAC) | (1 << 52), e - 1023);
    }
    let s = bits.leading_zeros() as i32 - 11;
    (bits << s, -1022 - s)
}
