// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! Logarithms: table-driven argument reduction (Tang 1990) in integer arithmetic (rules R1, R2).

use super::quick;
use super::round::{mul_128_64, split};
use super::tables::*;
use super::wide;

/// x = 2^k * (1 + r) / c exactly, with |r| <= 2^-8 in units of 2^-70 and c = RECIP[i] / 512.
#[inline(always)]
pub fn reduce(sig: u64, exp: i32) -> (usize, i32, i64) {
    let i = (sig >> 44) as usize & 0xff;
    let upper = (i >= SPLIT) as u32;
    let r = ((sig * RECIP[i] as u64) as i64).wrapping_sub(1i64 << (61 + upper));
    (i, exp + upper as i32, r << (9 - upper))
}

/// A non-zero real number: (-1)^neg * m / 2^127 * 2^top with the highest bit of m set.
pub struct Real {
    pub neg: bool,
    pub m: u128,
    pub top: i32,
}

/// Second stage of `pow`: binary logarithm of a positive finite number other than 1 in 128-bit integers.
/// The error is below 2^-68.1 relative and below 2^-75.6 absolute (R2).
#[inline(always)]
pub fn log2_second(sig: u64, exp: i32) -> Real {
    let (i, k, r) = reduce(sig, exp);
    // terms from r^3 on: below 2^-17 of the sum, so that double precision suffices
    let f = r as f64;
    let f2 = f * f;
    let c = &LOG2_CK;
    let tail = f2 * ((c[0] + f * c[1]) + f2 * ((c[2] + f * c[3]) + f2 * ((c[4] + f * c[5]) + f2 * c[6]))); // 2^-78
    // p = log(1+r)/r in units of 2^-120; always positive
    let p = (LOG2_C1 + ((r as i128 * LOG2_C2 as i128) >> 13) + ((tail as i64 as i128) << 42)) as u128;
    let a = r.unsigned_abs();
    if k == 0 && RECIP[i] == 512 {
        // no constants to add: keep the relative precision for arguments next to 1
        let s = a.leading_zeros();
        let v = mul_128_64(p, a << s); // 2^-(126+s)
        let z = v.leading_zeros();
        return Real { neg: r < 0, m: v << z, top: 1 - z as i32 - s as i32 };
    }
    let v = (mul_128_64(p, a) >> 10) as i128; // 2^-116
    let v = if r < 0 { -v } else { v };
    let sum = ((k as i128) << 116) + (LOG2_T[i] >> 4) + v;
    let m = sum.unsigned_abs();
    let z = m.leading_zeros();
    Real { neg: sum < 0, m: m << z, top: 11 - z as i32 }
}

/// Shared frame of log and log10: special cases of the Javadoc, first stage, exact stage.
#[inline(always)]
fn log_any<const DEC: bool>(x: f64) -> f64 {
    let bits = x.to_bits();
    if bits.wrapping_sub(1) >= 0x7fef_ffff_ffff_ffff {
        return if bits << 1 == 0 {
            f64::NEG_INFINITY
        } else if x == f64::INFINITY {
            x
        } else {
            f64::NAN
        };
    }
    let (sig, exp) = split(bits);
    let (hi, lo, err) = quick::log::<DEC>(sig, exp);
    match quick::settle(hi, lo, err) {
        Some(v) => v,
        None => exact::<DEC>(sig, exp, x < 1.0),
    }
}

#[cold]
#[inline(never)]
fn exact<const DEC: bool>(sig: u64, exp: i32, negative: bool) -> f64 {
    let w = if DEC { wide::log10(sig, exp) } else { wide::ln(sig, exp) };
    f64::from_bits(w.round_bits() | (negative as u64) << 63)
}

/// Decimal logarithm, correctly rounded.
pub fn log10(x: f64) -> f64 {
    log_any::<true>(x)
}

/// Natural logarithm, correctly rounded.
pub fn log(x: f64) -> f64 {
    log_any::<false>(x)
}
