// Clean-room unit 01: elementary functions of java.lang.Math.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/math.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 01.

//! `log1p` and `expm1`: translation of s_log1p.c and s_expm1.c of fdlibm 5.3 (https://netlib.org/fdlibm/), rule R7.
//!
//! Notice of s_log1p.c:
//! ====================================================
//! Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//!
//! Developed at SunSoft, a Sun Microsystems, Inc. business.
//! Permission to use, copy, modify, and distribute this
//! software is freely granted, provided that this notice
//! is preserved.
//! ====================================================
//!
//! Notice of s_expm1.c:
//! ====================================================
//! Copyright (C) 2004 by Sun Microsystems, Inc. All rights reserved.
//!
//! Permission to use, copy, modify, and distribute this
//! software is freely granted, provided that this notice
//! is preserved.
//! ====================================================

const LN2_HI: f64 = f64::from_bits(0x3fe62e42_fee00000);
const LN2_LO: f64 = f64::from_bits(0x3dea39ef_35793c76);
const INV_LN2: f64 = f64::from_bits(0x3ff71547_652b82fe);

const LP: [f64; 7] = [
    f64::from_bits(0x3FE55555_55555593),
    f64::from_bits(0x3FD99999_9997FA04),
    f64::from_bits(0x3FD24924_94229359),
    f64::from_bits(0x3FCC71C5_1D8E78AF),
    f64::from_bits(0x3FC74664_96CB03DE),
    f64::from_bits(0x3FC39A09_D078C69F),
    f64::from_bits(0x3FC2F112_DF3E5244),
];

const Q: [f64; 5] = [
    f64::from_bits(0xBFA11111_111110F4),
    f64::from_bits(0x3F5A01A0_19FE5585),
    f64::from_bits(0xBF14CE19_9EAADBB7),
    f64::from_bits(0x3ED0CFCA_86E65239),
    f64::from_bits(0xBE8AFDB7_6E09C32D),
];

fn high(x: f64) -> i32 {
    (x.to_bits() >> 32) as i32
}

fn with_high(x: f64, h: i32) -> f64 {
    f64::from_bits(x.to_bits() & 0xffff_ffff | (h as u32 as u64) << 32)
}

/// ln(1 + x)
pub fn log1p(x: f64) -> f64 {
    let hx = high(x);
    let ax = hx & 0x7fff_ffff;
    let (mut k, mut f, mut hu, mut c) = (1, 0.0, 1, 0.0);
    if hx < 0x3FDA_827A {
        if ax >= 0x3ff0_0000 {
            return if x == -1.0 { f64::NEG_INFINITY } else { f64::NAN };
        }
        if ax < 0x3e20_0000 {
            return if ax < 0x3c90_0000 { x } else { x - x * x * 0.5 };
        }
        if hx > 0 || hx <= 0xbfd2_bec3_u32 as i32 {
            k = 0;
            f = x;
        }
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    if k != 0 {
        let mut u;
        if hx < 0x4340_0000 {
            u = 1.0 + x;
            hu = high(u);
            k = (hu >> 20) - 1023;
            c = if k > 0 { 1.0 - (u - x) } else { x - (u - 1.0) };
            c /= u;
        } else {
            u = x;
            hu = high(u);
            k = (hu >> 20) - 1023;
        }
        hu &= 0x000f_ffff;
        if hu < 0x6a09e {
            u = with_high(u, hu | 0x3ff0_0000);
        } else {
            k += 1;
            u = with_high(u, hu | 0x3fe0_0000);
            hu = (0x0010_0000 - hu) >> 2;
        }
        f = u - 1.0;
    }
    let kd = k as f64;
    let hfsq = 0.5 * f * f;
    if hu == 0 {
        if f == 0.0 {
            return if k == 0 { 0.0 } else { kd * LN2_HI + (c + kd * LN2_LO) };
        }
        let r = hfsq * (1.0 - f64::from_bits(0x3FE5_5555_5555_5555) * f);
        return if k == 0 { f - r } else { kd * LN2_HI - ((r - (kd * LN2_LO + c)) - f) };
    }
    let s = f / (2.0 + f);
    let z = s * s;
    let r = z * (LP[0] + z * (LP[1] + z * (LP[2] + z * (LP[3] + z * (LP[4] + z * (LP[5] + z * LP[6]))))));
    if k == 0 {
        f - (hfsq - s * (hfsq + r))
    } else {
        kd * LN2_HI - ((hfsq - (s * (hfsq + r) + (kd * LN2_LO + c))) - f)
    }
}

/// e^x - 1
pub fn expm1(x: f64) -> f64 {
    let mut x = x;
    let negative = x.is_sign_negative();
    let hx = high(x) & 0x7fff_ffff;
    if hx >= 0x4043_687A {
        if hx >= 0x4086_2E42 {
            if hx >= 0x7ff0_0000 {
                return if x.is_nan() {
                    x + x
                } else if negative {
                    -1.0
                } else {
                    x
                };
            }
            if x > f64::from_bits(0x40862E42_FEFA39EF) {
                return f64::INFINITY;
            }
        }
        if negative {
            return -1.0;
        }
    }
    let (mut k, mut c) = (0, 0.0);
    if hx > 0x3fd6_2e42 {
        let (hi, lo);
        if hx < 0x3FF0_A2B2 {
            if negative {
                (hi, lo, k) = (x + LN2_HI, -LN2_LO, -1);
            } else {
                (hi, lo, k) = (x - LN2_HI, LN2_LO, 1);
            }
        } else {
            k = (INV_LN2 * x + if negative { -0.5 } else { 0.5 }) as i32;
            let t = k as f64;
            hi = x - t * LN2_HI;
            lo = t * LN2_LO;
        }
        x = hi - lo;
        c = (hi - x) - lo;
    } else if hx < 0x3c90_0000 {
        return x;
    }
    let hfx = 0.5 * x;
    let hxs = x * hfx;
    let r1 = 1.0 + hxs * (Q[0] + hxs * (Q[1] + hxs * (Q[2] + hxs * (Q[3] + hxs * Q[4]))));
    let t = 3.0 - r1 * hfx;
    let mut e = hxs * ((r1 - t) / (6.0 - x * t));
    if k == 0 {
        return x - (x * e - hxs);
    }
    e = x * (e - c) - c;
    e -= hxs;
    if k == -1 {
        return 0.5 * (x - e) - 0.5;
    }
    if k == 1 {
        return if x < -0.25 { -2.0 * (e - (x + 0.5)) } else { 1.0 + 2.0 * (x - e) };
    }
    let scale = |y: f64| with_high(y, high(y).wrapping_add(k << 20));
    if k <= -2 || k > 56 {
        return scale(1.0 - (e - x)) - 1.0;
    }
    if k < 20 {
        let t = with_high(1.0, 0x3ff0_0000 - (0x20_0000 >> k));
        scale(t - (e - x))
    } else {
        let t = with_high(1.0, (0x3ff - k) << 20);
        scale(x - (e + t) + 1.0)
    }
}
