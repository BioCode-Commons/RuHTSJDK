// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! `pow` and `exp`: 2^(y log2 x) with table-driven reduction (Tang 1989) in integer arithmetic (rules R4, R5).

use super::logs::{log2_second, Real};
use super::quick::{self, Factor};
use super::round::{mul_128_64, round, split};
use super::tables::*;
use super::wide;

/// 2^z for z in units of 2^-116. Relative error below 2^-68 (R4).
#[inline(always)]
fn exp2_fixed(z: i128) -> Real {
    let n = (z >> 116) as i32;
    let j = (z >> 108) as usize & 0xff;
    let g = (z >> 45) as i64 & i64::MAX; // fraction below 2^-8 in units of 2^-71
    // terms from g^2 on in double precision: below 2^-18
    let f = g as f64;
    let f2 = f * f;
    let c = &EXP2_CK;
    let tail = f2 * ((c[0] + f * c[1]) + f2 * ((c[2] + f * c[3]) + f2 * c[4])); // 2^-79
    let h = ((g as u128 * EXP2_C1 as u128) >> 63) as u64 + ((tail as i64 as u64) >> 7); // 2^g - 1 in units of 2^-72
    let t = EXP2_T[j];
    let m = t + (((t >> 64) * h as u128) >> 8); // 2^-126, in [1, 2]
    let s = m.leading_zeros();
    Real { neg: false, m: m << s, top: n + 1 - s as i32 }
}

/// 2^(y * l) and the bound of its error in units of the last bit of m. `exact`: l is a constant with 127 correct bits,
/// not a result of `log2_second`. Err if |z| >= 2048: the result overflows (true) or underflows to zero (false).
#[inline(always)]
fn exp2_product(l: Real, exact: bool, y: f64) -> Result<(Real, u128), bool> {
    let (sy, ey) = split(y.to_bits() << 1 >> 1);
    let neg = l.neg != (y < 0.0);
    let p = mul_128_64(l.m, sy << 11); // |z| = p / 2^126 * 2^e
    let e = l.top + ey;
    if e >= 11 || (e == 10 && p >> 127 != 0) {
        return Err(!neg); // |z| >= 2048
    }
    let z = if e < -100 { 0 } else { (p >> (10 - e)) as i128 }; // 2^-116
    // ln 2 times the error of z, which is below |y| 2^-75.6 and below |z| 2^-68.1 (R4)
    let err = (1 << 60) + if exact { 0 } else { 1 << (ey + 53).min(e + 62).max(0) };
    Ok((exp2_fixed(if neg { -z } else { z }), err))
}

/// Rounds the second stage or asks the last one.
#[inline(always)]
fn finish(r: Result<(Real, u128), bool>, last: impl Fn() -> wide::Wide) -> f64 {
    let bits = match r {
        Ok((v, err)) => round(v.m, v.top, err).unwrap_or_else(|| last().round_bits()),
        Err(true) => 0x7ff << 52,
        Err(false) => 0,
    };
    f64::from_bits(bits)
}

/// Is y an integer, and is it odd?
fn parity(y: f64) -> (bool, bool) {
    let a = y.abs();
    if a >= 9007199254740992.0 {
        return (true, false);
    }
    let i = a as u64;
    (i as f64 == a, i as f64 == a && i & 1 == 1)
}

/// Every case with a zero, infinite, NaN or negative operand, following the list in the Javadoc of Math.pow.
#[cold]
fn pow_special(x: f64, y: f64) -> f64 {
    if y == 0.0 {
        return 1.0;
    }
    if x.is_nan() || y.is_nan() {
        return f64::NAN;
    }
    let a = x.abs();
    if y.is_infinite() {
        return if a == 1.0 {
            f64::NAN
        } else if (a > 1.0) == (y > 0.0) {
            f64::INFINITY
        } else {
            0.0
        };
    }
    let (integer, odd) = parity(y);
    let sign = if x.is_sign_negative() && odd { -1.0 } else { 1.0 };
    if a == 0.0 || a.is_infinite() {
        return sign * if (a == 0.0) == (y > 0.0) { 0.0 } else { f64::INFINITY };
    }
    if !integer {
        return f64::NAN; // only negative finite x arrive here
    }
    sign * pow(a, y)
}

/// Power function, correctly rounded; special cases as in the Javadoc of `java.lang.Math.pow`.
pub fn pow(x: f64, y: f64) -> f64 {
    let bx = x.to_bits();
    let ay = y.to_bits() << 1;
    if bx.wrapping_sub(1) >= 0x7fef_ffff_ffff_ffff || ay.wrapping_sub(1) >= 0xffdf_ffff_ffff_ffff {
        return pow_special(x, y);
    }
    if x == 1.0 {
        return 1.0;
    }
    let first = match bx {
        TEN => quick::exp(y, Factor::constant(LN10_D)),
        TWO => quick::exp(y, Factor::constant(LN2_D)),
        E => quick::exp(y, Factor::constant(LN_E_D)),
        _ => {
            let (sig, exp) = split(bx);
            quick::exp(y, quick::ln_factor(sig, exp))
        }
    };
    first.unwrap_or_else(|| pow_second(x, y))
}

const TWO: u64 = 0x4000_0000_0000_0000;
const TEN: u64 = 0x4024_0000_0000_0000;
/// The double nearest to e, which is Math.exp(1).
const E: u64 = 0x4005_bf0a_8b14_5769;

/// Second stage; also all results outside the range of normal numbers.
#[inline(never)]
fn pow_second(x: f64, y: f64) -> f64 {
    let constant = match x.to_bits() {
        TEN => Some((LOG2_10, 1)),
        E => Some((LOG2_E, 0)),
        TWO => Some((1 << 127, 0)),
        _ => None,
    };
    let r = match constant {
        Some((m, top)) => exp2_product(Real { neg: false, m, top }, true, y),
        None => {
            let (sig, exp) = split(x.to_bits());
            exp2_product(log2_second(sig, exp), false, y)
        }
    };
    finish(r, || wide::pow(x, y))
}

/// Exponential function, correctly rounded.
pub fn exp(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x == 0.0 {
        return 1.0;
    }
    if x.is_infinite() {
        return if x > 0.0 { x } else { 0.0 };
    }
    quick::exp(x, Factor::constant((1.0, 0.0))).unwrap_or_else(|| exp_second(x))
}

#[inline(never)]
fn exp_second(x: f64) -> f64 {
    let l = Real { neg: false, m: LOG2_EXP1, top: 0 };
    finish(exp2_product(l, true, x), || wide::exp(x))
}

#[cfg(test)]
pub fn second_for_test(x: f64, y: f64) -> Option<(u128, i32, u128)> {
    let (sig, exp) = split(x.to_bits());
    exp2_product(log2_second(sig, exp), false, y).ok().map(|(r, e)| (r.m, r.top, e))
}
