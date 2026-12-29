// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! First stage in double arithmetic (rules R1, R4, R5). The leading terms are formed without rounding error by splitting
//! the operands (Dekker), the rest is small enough for plain operations. The callers round only if the error bound allows it.

use super::tables::*;

/// Keeps the first 26 significant bits.
#[inline(always)]
fn head(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & !((1 << 27) - 1))
}

/// Rounds hi + lo, |lo| much smaller than |hi|, if every number within `err` of it rounds alike.
#[inline(always)]
pub fn settle(hi: f64, lo: f64, err: f64) -> Option<f64> {
    let a = hi + (lo - err);
    if a == hi + (lo + err) { Some(a) } else { None }
}

/// Decimal (`DEC`) or natural logarithm of sig * 2^(exp-52) as hi + lo and a bound of the absolute error.
#[inline(always)]
pub fn log<const DEC: bool>(sig: u64, exp: i32) -> (f64, f64, f64) {
    let (table, two, c) = if DEC { (&LOG10_D, LOG10_2D, &LOG10_DK) } else { (&LN_D, LN_2D, &LN_DK) };
    let i = (sig >> 44) as usize & 0xff;
    let upper = (i >= SPLIT) as i32;
    let k = (exp + upper) as f64;
    // x = 2^k (1 + r) / c_i; the integer has at most 53 significant bits, r is exact
    let r = ((sig * RECIP[i] as u64) << (1 - upper)).wrapping_sub(1 << 62) as i64 as f64 * TWO_M62;
    let r2 = r * r;
    let tail = r2 * ((c[0] + r * c[1]) + (r2 * (c[2] + r * c[3]) + (r2 * r2) * ((c[4] + r * c[5]) + r2 * c[6])));
    let (first, second) = if DEC {
        let rh = head(r);
        (rh * INV_LN10_D.0, rh * INV_LN10_D.1 + (r - rh) * LOG10_E)
    } else {
        (r, 0.0)
    };
    // exact: both terms are multiples of 2^-42 below 2^10
    let base = k * two.0 + table[i].0;
    let hi = base + first;
    let lo = (first - (hi - base)) + (second + tail) + (table[i].1 + k * two.1);
    (hi, lo, r2 * TWO_M51 + (r.abs() + base.abs()) * TWO_M76)
}

const TWO_M62: f64 = f64::from_bits((1023 - 62) << 52);
/// Bound of the rounding and truncation errors: r^2 2^-51 + (|r| + |base|) 2^-76 (sum in MODEL.md, R2).
const TWO_M51: f64 = f64::from_bits((1023 - 51) << 52);
const TWO_M76: f64 = f64::from_bits((1023 - 76) << 52);
const LOG10_E: f64 = std::f64::consts::LOG10_E;

/// (hi + lo) 2^n, hi + lo close to [1, 2), with an absolute error of the sum below err.
pub struct Power {
    pub hi: f64,
    pub lo: f64,
    pub err: f64,
    pub n: i32,
}

/// A number b = b1 + b2 that is to be multiplied: b1 has at most 27 bits, |b2| < 2^-25 |b1|, `sum` is b in double precision
/// and `err` bounds its absolute error.
#[derive(Clone, Copy)]
pub struct Factor {
    pub b1: f64,
    pub b2: f64,
    pub sum: f64,
    pub err: f64,
}

impl Factor {
    pub const fn constant(b: (f64, f64)) -> Factor {
        Factor { b1: b.0, b2: b.1, sum: b.0 + b.1, err: 0.0 }
    }
}

/// e^(y b). None if the result may lie outside the range of normal numbers.
#[inline(always)]
pub fn exp_parts(y: f64, b: Factor) -> Option<Power> {
    let Factor { b1, b2, sum, err: rel } = b;
    let z = y * sum;
    let t = z * INV_STEP;
    if t.abs() >= 261000.0 {
        return None;
    }
    // nearest integer through the last bits of a large constant
    const SHIFT: f64 = 6755399441055744.0; // 1.5 * 2^52
    let s = t + SHIFT;
    let n = s.to_bits() as i32;
    let nf = s - SHIFT;
    let yh = head(y);
    // y b = n ln2/256 + d + e, d exact
    let d = yh * b1 - nf * STEP_D.0;
    let e = ((y - yh) * b1 + y * b2) - nf * STEP_D.1;
    let g = d + e;
    let g2 = g * g;
    let q = g2 * ((0.5 + g * (1.0 / 6.0)) + g2 * ((1.0 / 24.0) + g * (1.0 / 120.0) + g2 * (1.0 / 720.0)));
    let (th, tl) = EXP_D[n as usize & 0xff];
    let dh = head(d);
    let first = th * dh; // exact: 27 + 26 bits
    let hi = th + first;
    let lo = (first - (hi - th)) + (tl + (tl * dh + (th + tl) * ((d - dh) + (e + q))));
    let err = z.abs() * TWO_M74 + TWO_M69 + y.abs() * rel;
    Some(Power { hi, lo, err: 2.0 * err, n: n >> 8 })
}

/// The same, rounded; None if the error bound does not allow it.
#[inline(always)]
pub fn exp(y: f64, b: Factor) -> Option<f64> {
    let p = exp_parts(y, b)?;
    let v = settle(p.hi, p.lo, p.err)?;
    Some(f64::from_bits(v.to_bits().wrapping_add((p.n as i64 as u64) << 52)))
}

const TWO_M69: f64 = f64::from_bits((1023 - 69) << 52);
const TWO_M74: f64 = f64::from_bits((1023 - 74) << 52);

/// Natural logarithm of sig * 2^(exp-52) as a factor.
#[inline(always)]
pub fn ln_factor(sig: u64, exp: i32) -> Factor {
    let (hi, lo, err) = log::<false>(sig, exp);
    let sum = hi + lo;
    let b1 = head(sum);
    Factor { b1, b2: (hi - b1) + lo, sum, err }
}
