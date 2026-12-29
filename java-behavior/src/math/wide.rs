// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! Second path: the same reductions in 256-bit integers, used when the first approximation lies too close to a
//! rounding boundary (rule R3). Relative error below 2^-215 (MODEL.md, R6).

use super::logs::reduce;
use super::round::split;
use super::tables::*;

/// Little-endian limbs.
type U256 = [u64; 4];

/// m / 2^255 * 2^top with the highest bit of m set.
pub struct Wide {
    pub m: U256,
    pub top: i32,
}

fn mul_word(a: &U256, b: u64) -> [u64; 5] {
    let mut out = [0; 5];
    let mut carry = 0u64;
    for i in 0..4 {
        let t = a[i] as u128 * b as u128 + carry as u128;
        out[i] = t as u64;
        carry = (t >> 64) as u64;
    }
    out[4] = carry;
    out
}

/// Upper half of the 512-bit product.
fn mul_high(a: &U256, b: &U256) -> U256 {
    let mut out = [0u64; 8];
    for i in 0..4 {
        let mut carry = 0u64;
        for j in 0..4 {
            let t = a[i] as u128 * b[j] as u128 + out[i + j] as u128 + carry as u128;
            out[i + j] = t as u64;
            carry = (t >> 64) as u64;
        }
        out[i + 4] = carry;
    }
    [out[4], out[5], out[6], out[7]]
}

/// Sum modulo 2^256 and the carry.
fn add(a: &U256, b: &U256) -> (U256, bool) {
    let mut out = [0; 4];
    let mut carry = false;
    for i in 0..4 {
        let (s, c) = a[i].overflowing_add(b[i]);
        let (s, d) = s.overflowing_add(carry as u64);
        out[i] = s;
        carry = c | d;
    }
    (out, carry)
}

fn neg(a: &U256) -> U256 {
    add(&a.map(|v| !v), &[1, 0, 0, 0]).0
}

fn shl(a: &U256, n: u32) -> U256 {
    let (w, b) = ((n / 64) as usize, n % 64);
    let mut out = [0; 4];
    for i in w..4 {
        out[i] = a[i - w] << b;
        if b > 0 && i > w {
            out[i] |= a[i - w - 1] >> (64 - b);
        }
    }
    out
}

fn shr(a: &U256, n: u32) -> U256 {
    let (w, b) = ((n / 64) as usize, n % 64);
    let mut out = [0; 4];
    for i in 0..4usize.saturating_sub(w) {
        out[i] = a[i + w] >> b;
        if b > 0 && i + w + 1 < 4 {
            out[i] |= a[i + w + 1] << (64 - b);
        }
    }
    out
}

/// Shifts the highest set bit to bit 255; the value is a / 2^255 * 2^top.
fn normal(a: &U256, top: i32) -> Wide {
    let mut z = 0;
    for w in a.iter().rev() {
        z += w.leading_zeros();
        if *w != 0 {
            break;
        }
    }
    Wide { m: shl(a, z.min(255)), top: top - z as i32 }
}

/// Upper 256 bits of a 320-bit number (after normalisation of its value a / 2^319 * 2^top).
fn normal5(a: &[u64; 5], top: i32) -> Wide {
    let z = a[4].leading_zeros();
    let mut m = [0; 4];
    for i in 0..4 {
        m[i] = a[i + 1] << z | if z > 0 { a[i] >> (64 - z) } else { 0 };
    }
    Wide { m, top: top - z as i32 }
}

impl Wide {
    /// Bits of the nearest double. A value within 2^-199 (relative) of the middle between two neighbours is taken
    /// for the middle itself, which rounds to even.
    pub fn round_bits(&self) -> u64 {
        if self.top > 1023 {
            return 0x7ff << 52;
        }
        let keep = if self.top >= -1022 { 53 } else { 53 - (-1022 - self.top) };
        if keep < 0 {
            return 0;
        }
        let hi = (self.m[3] as u128) << 64 | self.m[2] as u128;
        let lo = (self.m[1] as u128) << 64 | self.m[0] as u128;
        let shift = 128 - keep as u32;
        let (q, rest) = if keep == 0 { (0, hi) } else { ((hi >> shift) as u64, hi & ((1 << shift) - 1)) };
        let half = 1u128 << (shift - 1);
        const NEAR: u128 = 1 << 56;
        let tie = rest == half && lo < NEAR || rest == half - 1 && lo > u128::MAX - NEAR;
        let up = if tie { q & 1 == 1 } else { rest >= half };
        let q = q + up as u64;
        if self.top >= -1022 {
            (((self.top + 1022) as u64) << 52) + q
        } else {
            q
        }
    }
}

/// ln(1+r)/r in units of 2^-255, r in units of 2^-70, |r| <= 2^-8: alternating series, Horner's scheme.
fn ln_series(r: i64) -> U256 {
    let a = r.unsigned_abs();
    let mut s = INV_X[33];
    for k in (1..33).rev() {
        let p = mul_word(&s, a); // 2^-326
        let mut t = shr(&[p[1], p[2], p[3], p[4]], 6 + (k == 1) as u32);
        if r > 0 {
            t = neg(&t);
        }
        let c = if k == 1 { [0, 0, 0, 1 << 63] } else { INV_X[k] };
        s = add(&c, &t).0;
    }
    s
}

/// |ln x|; the sign is known to the caller from the first path.
pub fn ln(sig: u64, exp: i32) -> Wide {
    let (i, k, r) = reduce(sig, exp);
    let a = r.unsigned_abs();
    let p = mul_word(&ln_series(r), a); // |ln(1+r)| in 2^-325
    if k == 0 && RECIP[i] == 512 {
        return normal5(&p, -6);
    }
    // everything in 2^-240, two's complement
    let v = shr(&[p[1], p[2], p[3], p[4]], 21);
    let v = if r < 0 { neg(&v) } else { v };
    let t = mul_word(&LN2_X, k.unsigned_abs() as u64);
    let t = [t[0] >> 16 | t[1] << 48, t[1] >> 16 | t[2] << 48, t[2] >> 16 | t[3] << 48, t[3] >> 16 | t[4] << 48];
    let t = if k < 0 { neg(&t) } else { t };
    let c = add(&shr(&LNX_T[i], 8), &neg(&[0, 0, 0, 1 << 48])).0;
    let s = add(&add(&t, &c).0, &v).0;
    let s = if s[3] >> 63 == 1 { neg(&s) } else { s };
    normal(&s, 15)
}

/// |log10 x|
pub fn log10(sig: u64, exp: i32) -> Wide {
    let l = ln(sig, exp);
    normal(&mul_high(&l.m, &INV_LN10_X), l.top)
}

/// 2^(+-l * |y|) for a product below 2^11.
fn exp2(l: &Wide, negative: bool, y: f64) -> Wide {
    let (sy, ey) = split(y.abs().to_bits());
    let p = normal5(&mul_word(&l.m, sy << 11), l.top + ey + 1);
    let z = shr(&p.m, (11 - p.top).min(255) as u32); // 2^-244
    let z = if negative { neg(&z) } else { z };
    let n = (z[3] as i64 >> 52) as i32;
    let j = (z[3] >> 44) as usize & 0xff;
    let g = [z[0], z[1], z[2], z[3] & ((1 << 44) - 1)];
    let u = shl(&mul_high(&g, &LN2_X), 12); // g ln 2 in 2^-256
    let mut s = INV_FACT_X[24];
    for k in (2..24).rev() {
        s = add(&INV_FACT_X[k], &mul_high(&s, &u)).0;
    }
    let h = add(&u, &mul_high(&mul_high(&s, &u), &u)).0; // e^u - 1
    let (m, carry) = add(&EXP2X_T[j], &mul_high(&EXP2X_T[j], &h));
    if carry { Wide { m: [0, 0, 0, 1 << 63], top: n + 1 } } else { Wide { m, top: n } }
}

/// x^y for finite x > 0, x != 1, y != 0.
pub fn pow(x: f64, y: f64) -> Wide {
    let (sig, exp) = split(x.to_bits());
    let l = ln(sig, exp);
    let l = normal(&mul_high(&l.m, &INV_LN2_X), l.top + 1);
    exp2(&l, (x < 1.0) != (y < 0.0), y)
}

/// e^x for finite x != 0.
pub fn exp(x: f64) -> Wide {
    exp2(&Wide { m: INV_LN2_X, top: 0 }, x < 0.0, x)
}
