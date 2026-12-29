// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! Error bounds of the first two stages against the last one, and the special cases.

use super::quick::Factor;
use super::round::split;
use super::tables::*;
use super::{exp, expm1, log, log10, log1p, pow, quick, wide};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / 9007199254740992.0
    }
    /// uniform exponent and significand
    fn expo(&mut self, lo: i32, hi: i32) -> f64 {
        let e = lo + (self.next() % (hi - lo + 1) as u64) as i32;
        f64::from_bits(((e + 1023) as u64) << 52 | self.next() >> 12)
    }
}

/// (hi + lo) - w * 2^-shift for w > 0
fn distance(hi: f64, lo: f64, w: &wide::Wide, shift: i32) -> f64 {
    let top = w.top - shift;
    let m = (w.m[3] as u128) << 64 | w.m[2] as u128; // units of 2^(top-127)
    let (s, e) = split(hi.to_bits());
    let up = e - top + 74; // position of the last bit of s; a borrow of one bit may occur, so work two bits lower
    let h = if up >= 1 { (s as u128) << (up - 1) } else { panic!("far") };
    let d = h.wrapping_sub(m >> 2) as i128; // units of 2^(top-125)
    d as f64 * 2f64.powi(top - 125) + lo
}

fn abs_parts(v: (f64, f64, f64)) -> (f64, f64, f64) {
    if v.0 < 0.0 { (-v.0, -v.1, v.2) } else { v }
}

#[test]
fn first_stage_logarithms() {
    let mut r = Rng(1);
    for dec in [false, true] {
        let (mut worst, mut open) = (0.0f64, 0);
        let n = 3_000_000;
        for i in 0..n {
            let x = match i % 4 {
                0 => r.expo(-1022, 1023),
                1 => 0.5 + 1.5 * r.unit(),
                2 => 1.0 + (r.unit() - 0.5) * r.expo(-52, -5),
                _ => r.expo(-12, 2),
            };
            if x == 1.0 { continue; }
            let (s, e) = split(x.to_bits());
            let (hi, lo, err) = abs_parts(if dec { quick::log::<true>(s, e) } else { quick::log::<false>(s, e) });
            let w = if dec { wide::log10(s, e) } else { wide::ln(s, e) };
            worst = worst.max(distance(hi, lo, &w, 0).abs() / err);
            open += quick::settle(hi, lo, err).is_none() as u32;
        }
        println!("log dec={dec}: largest error / bound = {worst:.3}, passed on {open} of {n}");
        assert!(worst < 0.8);
    }
}

#[test]
fn first_stage_logarithms_powers_of_two() {
    for k in -1074..1024 {
        if k == 0 { continue; }
        let (s, e) = split(if k < -1022 { 1u64 << (k + 1074) } else { ((k + 1023) as u64) << 52 });
        for dec in [false, true] {
            let (hi, lo, err) = abs_parts(if dec { quick::log::<true>(s, e) } else { quick::log::<false>(s, e) });
            let w = if dec { wide::log10(s, e) } else { wide::ln(s, e) };
            assert!(distance(hi, lo, &w, 0).abs() < 0.8 * err);
        }
    }
}

#[test]
fn first_and_second_stage_powers() {
    let mut r = Rng(2);
    for kind in 0..6 {
        let (mut worst, mut open, mut worst2, mut open2, mut tried) = (0.0f64, 0, 0.0f64, 0, 0);
        for _ in 0..1_500_000 {
            let (x, y) = match kind {
                0 => (10.0, 10.0 - 335.0 * r.unit()),
                1 => (2.0, 10.0 - 1090.0 * r.unit()),
                2 => (f64::from_bits(0x4005_bf0a_8b14_5769), 10.0 - 740.0 * r.unit()),
                3 => (r.expo(-20, 20), (r.unit() - 0.5) * 60.0),
                4 => (1.0 + (r.unit() - 0.5) * r.expo(-40, -5), r.expo(0, 45)),
                _ => (r.expo(-1022, 1023), (r.unit() - 0.5) * r.expo(-60, 10)),
            };
            if x == 1.0 || y == 0.0 || !(y.abs() * x.ln().abs() < 700.0) { continue; }
            tried += 1;
            let w = wide::pow(x, y);
            let (s, e) = split(x.to_bits());
            let p = match kind {
                0 => quick::exp_parts(y, Factor::constant(LN10_D)),
                1 => quick::exp_parts(y, Factor::constant(LN2_D)),
                2 => quick::exp_parts(y, Factor::constant(LN_E_D)),
                _ => {
                    quick::exp_parts(y, quick::ln_factor(s, e))
                }
            };
            let p = p.unwrap();
            if p.err < 0.01 {
                let q = distance(p.hi, p.lo, &w, p.n).abs() / p.err;
                worst = worst.max(q);
            }
            open += quick::settle(p.hi, p.lo, p.err).is_none() as u32;
            let (m, top, err) = super::pow::second_for_test(x, y).unwrap();
            let v = (w.m[3] as u128) << 64 | w.m[2] as u128;
            if top == w.top {
                worst2 = worst2.max(m.abs_diff(v) as f64 / err as f64);
            }
            open2 += super::round::round(m, top, err).is_none() as u32;
        }
        println!("pow kind {kind}: first stage error/bound {worst:.3}, open {open}; second {worst2:.3}, open {open2}; of {tried}");
        assert!(worst < 0.8 && worst2 < 0.8);
    }
}

#[test]
fn exponential_first_stage() {
    let mut r = Rng(3);
    let mut worst = 0.0f64;
    for _ in 0..2_000_000 {
        let x = (r.unit() - 0.5) * r.expo(-60, 9) * 2.7;
        if x == 0.0 || x.abs() > 700.0 { continue; }
        let p = quick::exp_parts(x, Factor::constant((1.0, 0.0))).unwrap();
        worst = worst.max(distance(p.hi, p.lo, &wide::exp(x), p.n).abs() / p.err);
    }
    println!("exp: largest error / bound = {worst:.3}");
    assert!(worst < 0.8);
}

/// Halfway cases x^2, x^3: x with 27 resp. 18 bits gives 54-bit results, i.e. exact ties.
#[test]
fn exact_ties_round_to_even() {
    let mut r = Rng(4);
    let mut ties = 0;
    for _ in 0..200_000 {
        for (bits, p) in [(27, 2u32), (18, 3), (11, 5)] {
            let a = (r.next() >> (64 - bits)) | 1 << (bits - 1) | 1;
            let v = (a as u128).pow(p);
            let len = 128 - v.leading_zeros();
            if len != 54 { continue; }
            ties += 1;
            let want = v as f64; // integer to float conversion rounds to nearest even
            assert_eq!(pow(a as f64, p as f64), want);
            assert_eq!(pow(a as f64 / 1024.0, p as f64), want / 1024f64.powi(p as i32));
            // sqrt of an exact square, power 3/2
            assert_eq!(pow((a * a) as f64, 0.5), a as f64);
        }
    }
    assert!(ties > 10_000);
}

#[test]
fn edges() {
    assert_eq!(pow(2.0, -1074.0).to_bits(), 1);
    assert_eq!(pow(2.0, -1075.0).to_bits(), 0); // tie to even
    assert_eq!(pow(2.0, f64::from_bits((-1075f64).to_bits() - 1)).to_bits(), 1);
    assert_eq!(pow(2.0, 1024.0), f64::INFINITY);
    assert_eq!(pow(2.0, 1023.0), 2f64.powi(1023));
    assert_eq!(pow(10.0, -400.0).to_bits(), 0);
    assert_eq!(pow(10.0, 1e300), f64::INFINITY);
    assert_eq!(pow(10.0, -1e300).to_bits(), 0);
    assert_eq!(pow(1.0 + f64::EPSILON, f64::MAX), f64::INFINITY);
    assert_eq!(pow(10.0, 1e-320), 1.0);
    assert_eq!(pow(5e-324, 1.0).to_bits(), 1);
    assert_eq!(pow(f64::MAX, 1.0), f64::MAX);
    assert_eq!(pow(0.5, 1074.0).to_bits(), 1);
    for k in 0..=22 {
        assert_eq!(pow(10.0, k as f64), 10f64.powi(k));
        assert_eq!(log10(10f64.powi(k)), k as f64);
    }
    for k in -1022..1024 {
        assert_eq!(pow(2.0, k as f64).to_bits(), ((k + 1023) as u64) << 52);
    }
    assert_eq!(exp(1.0).to_bits(), 0x4005_bf0a_8b14_5769);
    assert_eq!(exp(-745.2).to_bits(), 0);
    assert_eq!(exp(-745.1).to_bits(), 1);
    assert_eq!(exp(709.79), f64::INFINITY);
    assert_eq!(exp(1e-300), 1.0);
}

#[test]
fn special_cases_of_the_javadoc() {
    let (inf, nan) = (f64::INFINITY, f64::NAN);
    for f in [log10 as fn(f64) -> f64, log] {
        assert!(f(nan).is_nan() && f(-1.0).is_nan() && f(-inf).is_nan() && f(-5e-324).is_nan());
        assert_eq!(f(inf), inf);
        assert_eq!((f(0.0), f(-0.0)), (-inf, -inf));
        assert_eq!(f(1.0).to_bits(), 0);
    }
    for v in [nan, inf, -inf, 0.0, -0.0, 3.5, -2.0] {
        assert_eq!((pow(v, 0.0), pow(v, -0.0)), (1.0, 1.0));
        assert!(pow(v, nan).is_nan());
    }
    assert!(pow(nan, 2.0).is_nan() && pow(1.0, inf).is_nan() && pow(-1.0, -inf).is_nan());
    assert_eq!((pow(1.5, inf), pow(-0.5, -inf), pow(1.5, -inf), pow(0.5, inf)), (inf, inf, 0.0, 0.0));
    assert_eq!((pow(0.0, 2.5), pow(inf, -1.0), pow(0.0, -1.0), pow(inf, 0.5)), (0.0, 0.0, inf, inf));
    let bits = |x: f64| x.to_bits();
    assert_eq!((bits(pow(-0.0, 3.0)), bits(pow(-0.0, 2.0)), bits(pow(-0.0, 0.5))), (bits(-0.0), 0, 0));
    assert_eq!((bits(pow(-inf, -3.0)), bits(pow(-inf, -2.0))), (bits(-0.0), 0));
    assert_eq!((pow(-0.0, -3.0), pow(-0.0, -2.0), pow(-inf, 3.0), pow(-inf, 2.0)), (-inf, inf, -inf, inf));
    assert_eq!((pow(-2.0, 3.0), pow(-2.0, 4.0)), (-8.0, 16.0));
    assert!(pow(-2.0, 0.5).is_nan());
    assert_eq!((exp(inf), exp(-inf).to_bits(), exp(0.0), exp(-0.0)), (inf, 0, 1.0, 1.0));
    assert!(exp(nan).is_nan() && log1p(nan).is_nan() && log1p(-1.5).is_nan() && expm1(nan).is_nan());
    assert_eq!((log1p(-1.0), log1p(inf), expm1(inf), expm1(-inf)), (-inf, inf, inf, -1.0));
    assert_eq!((bits(log1p(-0.0)), bits(expm1(-0.0))), (bits(-0.0), bits(-0.0)));
}

/// No input panics (run in debug mode this includes integer overflow), and negative bases follow the positive ones.
#[test]
fn any_bit_pattern() {
    let mut r = Rng(5);
    for _ in 0..1_000_000 {
        let (x, y) = (f64::from_bits(r.next()), f64::from_bits(r.next()));
        for f in [log10 as fn(f64) -> f64, log, exp, log1p, expm1] {
            f(x);
        }
        let near = f64::from_bits(1.0f64.to_bits().wrapping_add((r.next() >> 50).wrapping_sub(1 << 13)));
        for (b, e) in [(x, y), (near, y), (x, near), (x, 3.0), (10.0, y), (2.0, y)] {
            let v = pow(b, e);
            if b > 0.0 && !e.is_nan() && b.is_finite() {
                assert!(v >= 0.0);
            }
        }
if !x.is_nan() { assert_eq!(pow(-x.abs(), 3.0), -pow(x.abs(), 3.0)); }
    }
}
