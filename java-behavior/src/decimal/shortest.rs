// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Part A: `Double.toString` and `Float.toString`.
//!
//! Rules are numbered as in MODEL.md. The scaled arithmetic follows Giulietti's Schubfach paper (one multiple of
//! 10^(k+1), else one of two multiples of 10^k, round-to-odd products); interval, first digit count and ties are the
//! ones measured on the JVM.

use super::big::Big;
use super::pow10_table::{MIN_POW, POW10};
use super::text::{ascii8, trailing_zero_digits};
use std::cmp::Ordering;

/// Size of the buffer for [`write_double`] and [`write_float`]. The longest text has 25 bytes.
pub const TEXT_SIZE: usize = 32;

/// A positive decimal number `digits * 10^exp10`; `digits` may end in zeros. Zero is `0 * 10^0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Digits {
    pub digits: u64,
    pub exp10: i32,
}

/// floor(e * log10(2)) for |e| <= 1650.
#[inline]
pub(crate) fn floor_log10_pow2(e: i32) -> i32 {
    (e * 315_653) >> 20
}

/// floor(e * log2(10)) for |e| <= 1233.
#[inline]
pub(crate) fn floor_log2_pow10(e: i32) -> i32 {
    (e * 1_741_647) >> 19
}

pub(crate) static TEN: [u64; 20] = {
    let mut t = [1u64; 20];
    let mut i = 1;
    while i < 20 {
        t[i] = t[i - 1] * 10;
        i += 1;
    }
    t
};

#[inline]
pub(crate) fn number_of_digits(n: u64) -> usize {
    let approx = (floor_log10_pow2(64 - (n | 1).leading_zeros() as i32) + 1) as usize;
    approx - (approx > 1 && n < TEN[approx - 1]) as usize // approx is right or one too large
}

/// `n * g / 2^128`, the lowest bit of the result set if the exact product is no integer (round to odd).
/// `g` is a ceiling with an error below one unit, so an exact integer shows as a fraction below `n / 2^128 < 2^-68`;
/// probe `mindist.py` shows that every other fraction keeps a distance of more than 2^-66.2 from the integers.
#[inline]
fn mul_to_odd(g: u128, n: u64) -> u64 {
    let low = (g as u64) as u128 * n as u128;
    let sum = (g >> 64) * n as u128 + (low >> 64);
    let sticky = (sum as u64 != 0) | (low as u64 >= 1 << 60);
    (sum >> 64) as u64 | sticky as u64
}

/// Rules A2 to A4: the digits for `c * 2^q`, `c > 0`. `narrow`: the significand is a power of two (rule A3).
/// `closed`: the upper end of the interval belongs to it (rule A2).
#[inline(always)]
fn digits_of(c: u64, q: i32, narrow: bool, closed: bool) -> Digits {
    // Rule A3: with a power of two the half-width is a quarter of the gap above. Doubling c and halving 2^q gives it.
    let (c, q) = (c << narrow as u32, q - narrow as i32);
    let k = floor_log10_pow2(q);
    let g = POW10[(-k - MIN_POW) as usize];
    let shift = q + floor_log2_pow10(-k) + 1; // 2^q / 10^k = g * 2^shift / 2^128, in [1, 10)
    let y = mul_to_odd(g, (4 * c) << shift);
    let low = mul_to_odd(g, (4 * c - 2) << shift);
    let high = mul_to_odd(g, (4 * c + 2) << shift);
    let s = y >> 2;
    let t = s / 10 * 10;
    let below = low < 4 * t;
    let above = 4 * t + 40 < high + closed as u64;
    if below | above {
        return Digits { digits: t + 10 * !below as u64, exp10: k };
    }
    // Rule A4: the nearer neighbour, a tie to the even digit.
    let mid = 4 * s + 2;
    let up = (y > mid) | ((y == mid) & (s & 1 == 1));
    Digits { digits: s + up as u64, exp10: k }
}

/// Rules A5 and A6: at least two digits are tried. Matters for the first 1000 subnormals only, where the
/// interval is wide enough for a single digit.
#[cold]
fn digits_of_tiny(c: u64, unit: u128, exp_unit: i32) -> Digits {
    if c == 0 {
        return Digits { digits: 0, exp10: 0 };
    }
    // c * unit is the value in units of 10^exp_unit * 2^-64; the half-width of the interval is unit / 2 or unit / 4.
    let value = c as u128 * unit;
    let half = if c.is_power_of_two() { unit / 4 } else { unit / 2 };
    let mut place: u128 = 1 << 64;
    let mut e = exp_unit;
    while value / place >= 100 {
        place *= 10;
        e += 1;
    }
    if value >= place / 10 * 985 {
        // Rule A6: just below a power of ten the exponent is estimated one too high, and one digit is tried. So it is
        // for 9.881E-324 and 9.881E-323, not for the float 9.809E-45; no other value here depends on the limit.
        place *= 10;
        e += 1;
    }
    loop {
        let q = value / place;
        let r = value % place;
        if r < half || place - r < half || place < 10 {
            return Digits { digits: (q + (2 * r > place) as u128) as u64, exp10: e };
        }
        place /= 10;
        e -= 1;
    }
}

/// floor(2^-1074 * 10^326 * 2^64) and floor(2^-149 * 10^47 * 2^64).
const UNIT64: u128 = 9_113_902_524_445_496_865_137;
const UNIT32: u128 = 2_584_939_414_228_211_483_973;

/// Rule A7: a number from the first exponent without fraction bits up to below 2^63 is an integer, and its digits are
/// those of the integer after rounding away the largest power of ten that is not above a quarter of the ulp 2^q.
/// (No half can occur: 2^q divides `n`, and a half is an odd multiple of a smaller power of two.)
#[inline]
fn digits_of_integer(n: u64, q: i32) -> Digits {
    let z = floor_log10_pow2(q - 2).max(0);
    let unit = TEN[z as usize];
    Digits { digits: (n + unit / 2) / unit, exp10: z }
}

/// Rule A8: the last digit is not rounded up although the upper neighbour is nearer. This happens where the test
/// "r + h > 1" leaves the signed 64-bit range with the scale 2 * 5^26, that is for r + h >= 2^62 / 5^26, with r the
/// residual and h the half-width in units of the last place 10^z. `x` = c * 2^q, `least` the smallest such r * 10^z.
#[cold]
fn round_down_again(c: u64, q: i32, z: i32, least: u64, d: Digits) -> Digits {
    let unit = TEN[z as usize] as u128;
    let x = (c as u128) << q;
    let below = Digits { digits: (x / unit) as u64, exp10: z };
    // `d` has its last digit at 10^z and lies above x
    if d.exp10 == z && d.digits == below.digits + 1 && !d.digits.is_multiple_of(10) && (x % unit) as u64 >= least {
        below
    } else {
        d
    }
}

/// `bits` of a finite value; the sign is ignored.
#[inline]
pub(crate) fn digits_f64(bits: u64) -> Digits {
    let field = (bits >> 52) as i32 & 0x7ff;
    let fraction = bits & ((1 << 52) - 1);
    if field == 0 {
        return subnormal_f64(fraction);
    }
    let c = fraction | 1 << 52;
    let q = field - 1075;
    if (0..=10).contains(&q) {
        return digits_of_integer(c << q, q);
    }
    // The estimated power of ten (rule A6) reaches 27 within the binary exponent 86.
    let closed = q >= 34 && (q > 34 || c >= 5_749_451_434_785_453);
    let d = digits_of(c, q, fraction == 0, closed);
    if q == 32 && fraction != 0 {
        return round_down_again(c, q, 9, 947_366_451, d);
    }
    d
}

#[cold]
fn subnormal_f64(fraction: u64) -> Digits {
    if fraction < 1000 {
        return digits_of_tiny(fraction, UNIT64, -326);
    }
    digits_of(fraction, -1074, fraction.is_power_of_two(), false)
}

/// `bits` of a finite value; the sign is ignored.
#[inline]
pub(crate) fn digits_f32(bits: u32) -> Digits {
    let field = (bits >> 23) as i32 & 0xff;
    let fraction = (bits & 0x7f_ffff) as u64;
    if field == 0 {
        return subnormal_f32(fraction);
    }
    let c = fraction | 1 << 23;
    let q = field - 150;
    if (0..=39).contains(&q) {
        return digits_of_integer(c << q, q);
    }
    // No float lies on the end of its interval where that would count: 5^z would have to divide 2c + 1 with z > 10.
    let d = digits_of(c, q, fraction == 0, false);
    match q {
        62 if fraction != 0 => round_down_again(c, q, 18, 789_007_088_999_756_736, d),
        // Rule A8 with the estimate of rule A6: from here on 25 digits before the point are taken for 26.
        59 if c >= 16_623_203 => round_down_again(c, q, 17, 21_254_633_669_633_325, d),
        // The power of two 2^83 has the same halved h.
        60 if fraction == 0 => round_down_again(c, q, 17, 21_254_633_669_633_325, d),
        _ => d,
    }
}

#[cold]
fn subnormal_f32(fraction: u64) -> Digits {
    if fraction < 1000 {
        return digits_of_tiny(fraction, UNIT32, -47);
    }
    digits_of(fraction, -149, fraction.is_power_of_two(), false)
}

/// Compares the exact value of the finite positive double with its own text, `digits_f64(bits)`.
pub(crate) fn cmp_with_text(bits: u64, text: Digits) -> Ordering {
    let field = (bits >> 52) as i32 & 0x7ff;
    let fraction = bits & ((1 << 52) - 1);
    let (c, q) = if field == 0 { (fraction, -1074) } else { (fraction | 1 << 52, field - 1075) };
    let k = floor_log10_pow2(q);
    if text.exp10 == k {
        let y = mul_to_odd(POW10[(-k - MIN_POW) as usize], (4 * c) << (q + floor_log2_pow10(-k) + 1));
        return y.cmp(&(4 * text.digits));
    }
    // Powers of two (rule A3) and the first subnormals can have more digits than units of 10^k resolve.
    Big::from_u64(c).shl_exp(q, text.exp10).cmp(&Big::from_u64(text.digits).shl_exp(-q, -text.exp10))
}

/// Seventeen decimal digits: the first one, and the others as ASCII in one register, the second digit in the lowest byte.
#[derive(Clone, Copy)]
struct Text17 {
    first: u8,
    rest: u128,
    /// Digits up to the last one that is not zero.
    used: usize,
    /// The value is 0.digits * 10^point.
    point: i32,
}

/// Up to 17 digits, not zero.
#[inline(always)]
fn text17(d: Digits) -> Text17 {
    let mut n = d.digits;
    let mut e = d.exp10;
    if n < TEN[15] {
        let up = 17 - number_of_digits(n);
        n *= TEN[up];
        e -= up as i32;
    }
    // 16 or 17 digits in random order: a selection, no branch
    let short = n < TEN[16];
    n = if short { n * 10 } else { n };
    e -= short as i32;
    let first = n / TEN[16];
    let rest = n - first * TEN[16];
    let a = rest / 100_000_000;
    let (a, b) = (ascii8(a as u32), ascii8((rest - a * 100_000_000) as u32));
    Text17 {
        first: b'0' + first as u8,
        rest: a as u128 | (b as u128) << 64,
        used: 17 - trailing_zero_digits(a, b),
        point: e + 17,
    }
}

/// Seven to nine digits, as a float has them unless it is subnormal or an integer after rule A7.
#[inline(always)]
fn text9(d: Digits) -> Text17 {
    let n = d.digits;
    let up = (n < TEN[7]) as usize + (n < TEN[8]) as usize;
    let n = n * TEN[up];
    let first = n / TEN[8];
    let a = ascii8((n - first * TEN[8]) as u32);
    let zeros = 0x3030_3030_3030_3030;
    let used = 17 - trailing_zero_digits(a, zeros);
    Text17 { first: b'0' + first as u8, rest: a as u128 | (zeros as u128) << 64, used, point: d.exp10 - up as i32 + 9 }
}

/// Rule A1 (Javadoc of `Double.toString`): decimal notation from 10^-3 to below 10^7, else computerized scientific.
/// Everything is written from registers, with fixed lengths; what a store writes behind the text is overwritten or ignored.
#[inline(always)]
fn place(negative: bool, t: Text17, out: &mut [u8; TEXT_SIZE]) -> usize {
    out[0] = b'-';
    let p = negative as usize;
    if (1..=7).contains(&t.point) {
        let whole = t.point as usize;
        out[p] = t.first;
        out[p + 1..p + 17].copy_from_slice(&t.rest.to_le_bytes());
        out[p + whole] = b'.';
        // The digits behind the point move by one place; the zeros shifted in at the end lie behind the text.
        out[p + whole + 1..p + whole + 17]
            .copy_from_slice(&((t.rest >> (8 * (whole - 1))) | ZEROS_ABOVE[whole - 1]).to_le_bytes());
        return p + t.used.max(whole + 1) + 1;
    }
    if (-2..=0).contains(&t.point) {
        let zeros = (2 - t.point) as usize; // "0." and the zeros behind the point
        out[p..p + 4].copy_from_slice(b"0.00");
        out[p + zeros] = t.first;
        out[p + zeros + 1..p + zeros + 17].copy_from_slice(&t.rest.to_le_bytes());
        return p + zeros + t.used;
    }
    out[p] = t.first;
    out[p + 1] = b'.';
    out[p + 2..p + 18].copy_from_slice(&t.rest.to_le_bytes());
    push_exponent(t.point - 1, p + 1 + t.used.max(2), out)
}

/// Entry i: '0' in the i highest bytes.
static ZEROS_ABOVE: [u128; 7] = {
    let mut t = [0u128; 7];
    let mut i = 1;
    while i < 7 {
        t[i] = (t[i - 1] >> 8) | 0x30 << 120;
        i += 1;
    }
    t
};

/// Writes `E` and the exponent at `at`, returns the end.
#[inline]
fn push_exponent(e: i32, mut at: usize, out: &mut [u8; TEXT_SIZE]) -> usize {
    out[at] = b'E';
    out[at + 1] = b'-';
    at += 1 + (e < 0) as usize;
    let e = e.unsigned_abs();
    if e >= 100 {
        out[at] = b'0' + (e / 100) as u8;
        at += 1;
    }
    if e >= 10 {
        out[at] = b'0' + (e / 10 % 10) as u8;
        at += 1;
    }
    out[at] = b'0' + (e % 10) as u8;
    at + 1
}

/// 18 digits, which only rule A7 gives. The values are above 10^17, so the notation is scientific.
#[cold]
fn layout_long(negative: bool, d: Digits, out: &mut [u8; TEXT_SIZE]) -> usize {
    let mut n = d.digits;
    let mut used = number_of_digits(n);
    let exponent = used as i32 + d.exp10 - 1;
    while n.is_multiple_of(10) {
        n /= 10;
        used -= 1;
    }
    let p = negative as usize;
    out[0] = b'-';
    for i in (1..used.max(2)).rev() {
        out[p + 1 + i] = b'0' + if i < used { (n % 10) as u8 } else { 0 };
        if i < used {
            n /= 10;
        }
    }
    out[p] = b'0' + n as u8;
    out[p + 1] = b'.';
    push_exponent(exponent, p + 1 + used.max(2), out)
}

/// 2^52: adding it rounds a smaller non-negative number to an integer, which then stands in the low bits.
pub(crate) const INTEGERS: f64 = 4_503_599_627_370_496.0;

/// Rule A9, a consequence of A2 to A4. Let D = r / 10^4 round to x, with 10^-3 <= x < 10^7 (float: x < 1024). Multiples of
/// 10^-4 are further apart than the ulp of x, so D is the only one within half an ulp and no shorter decimal is. D is not
/// at a distance of exactly half an ulp, nor is x a power of two unless D = x: 10^4 has too few factors of two for it.
/// So the digit generation ends at D. (For float, the quotient is rounded twice; 2^-38 separates D from a midpoint.)
/// `r` < 10^11.
#[inline(always)]
fn write_ten_thousandths(negative: bool, r: u64, out: &mut [u8; TEXT_SIZE]) -> usize {
    let whole = r / 10_000;
    let f = ascii8(((r - whole * 10_000) * 10_000) as u32);
    let w = ascii8(whole as u32);
    // leading zeros of eight digits, but one digit stays
    let lead = (((w ^ 0x3030_3030_3030_3030) | 1 << 56).trailing_zeros() / 8) as usize;
    out[0] = b'-';
    let p = negative as usize;
    out[p..p + 8].copy_from_slice(&(w >> (8 * lead)).to_le_bytes());
    let point = p + 8 - lead;
    out[point] = b'.';
    out[point + 1..point + 9].copy_from_slice(&f.to_le_bytes());
    // the last fraction digit that is not zero, but one digit stays
    let last = 63 - ((f ^ 0x3030_3030_3030_3030) | 1).leading_zeros() as usize;
    point + 2 + last / 8
}

/// Writes the text of `Double.toString(x)` in Java 17 to the start of `out` and returns its length.
/// The bytes behind it are undefined ASCII or unchanged.
pub fn write_double(x: f64, out: &mut [u8; TEXT_SIZE]) -> usize {
    let bits = x.to_bits();
    let size = x.abs();
    if (1e-3..1e7).contains(&size) {
        // Rule A9
        let r = size * 1e4 + INTEGERS;
        if (r - INTEGERS) / 1e4 == size {
            return write_ten_thousandths(bits >> 63 != 0, r.to_bits() - INTEGERS.to_bits(), out);
        }
    }
    if x == 0.0 || !x.is_finite() {
        return special(x.is_nan(), x == 0.0, bits >> 63 != 0, out);
    }
    let d = digits_f64(bits);
    if d.digits >= TEN[17] {
        return layout_long(bits >> 63 != 0, d, out);
    }
    place(bits >> 63 != 0, text17(d), out)
}

/// Writes the text of `Float.toString(x)` in Java 17 to the start of `out` and returns its length, as [`write_double`].
pub fn write_float(x: f32, out: &mut [u8; TEXT_SIZE]) -> usize {
    let bits = x.to_bits();
    let size = x.abs() as f64;
    if (1e-3f32..1024.0).contains(&x.abs()) {
        // Rule A9
        let r = size * 1e4 + INTEGERS;
        if ((r - INTEGERS) / 1e4) as f32 == x.abs() {
            return write_ten_thousandths(bits >> 31 != 0, r.to_bits() - INTEGERS.to_bits(), out);
        }
    }
    if x == 0.0 || !x.is_finite() {
        return special(x.is_nan(), x == 0.0, bits >> 31 != 0, out);
    }
    let d = digits_f32(bits);
    let t = if (1_000_000..1_000_000_000).contains(&d.digits) { text9(d) } else { text17(d) };
    place(bits >> 31 != 0, t, out)
}

fn special(nan: bool, zero: bool, negative: bool, out: &mut [u8; TEXT_SIZE]) -> usize {
    let text: &[u8] = match (nan, zero, negative) {
        (true, ..) => b"NaN",
        (_, true, false) => b"0.0",
        (_, true, true) => b"-0.0",
        (_, _, false) => b"Infinity",
        (_, _, true) => b"-Infinity",
    };
    out[..text.len()].copy_from_slice(text);
    text.len()
}

/// Appends the text of `Double.toString(x)` in Java 17.
#[inline]
pub fn double_to_string(x: f64, out: &mut String) {
    let mut buf = [b' '; TEXT_SIZE];
    let len = write_double(x, &mut buf);
    append(&buf, len, out);
}

/// Appends the text of `Float.toString(x)` in Java 17.
#[inline]
pub fn float_to_string(x: f32, out: &mut String) {
    let mut buf = [b' '; TEXT_SIZE];
    let len = write_float(x, &mut buf);
    append(&buf, len, out);
}

/// Appends the text of `Double.toString(x)` in Java 17 as bytes.
#[inline]
pub fn double_to_bytes(x: f64, out: &mut Vec<u8>) {
    append_with(out, |buf| write_double(x, buf));
}

/// Appends the text of `Float.toString(x)` in Java 17 as bytes.
#[inline]
pub fn float_to_bytes(x: f32, out: &mut Vec<u8>) {
    append_with(out, |buf| write_float(x, buf));
}

#[inline]
fn append(buf: &[u8; TEXT_SIZE], len: usize, out: &mut String) {
    if let Ok(s) = std::str::from_utf8(buf) {
        let end = out.len() + len;
        out.push_str(s);
        out.truncate(end);
    }
}

/// Lets `write` fill the end of the vector in place: no copy, and no bytes read back.
#[inline]
fn append_with(out: &mut Vec<u8>, write: impl FnOnce(&mut [u8; TEXT_SIZE]) -> usize) {
    let start = out.len();
    out.extend_from_slice(&[0; TEXT_SIZE]);
    if let Some(buf) = out.last_chunk_mut() {
        let len = write(buf);
        out.truncate(start + len);
    }
}

#[cfg(test)]
mod timing {
    use super::*;
    use std::hint::black_box;
    /// cargo test --release -- --ignored --nocapture parts_timing
    #[test]
    #[ignore]
    fn parts_timing() {
        let sets: [(&str, Vec<f64>); 3] = [
            ("two decimals", (0..20000u64).map(|i| (i * 7919 * 65537 % 100_000 + 1) as f64 / 100.0).collect()),
            ("k/n", (0..20000u64).map(|i| (i * 7919 % 4999 + 1) as f64 / (i * 65537 % 5000 + 1) as f64).collect()),
            ("same value", vec![0.37; 20000]),
        ];
        for (name, xs) in &sets {
            let time = |f: &mut dyn FnMut(f64)| {
                let mut best = f64::MAX;
                for _ in 0..60 {
                    let t = std::time::Instant::now();
                    for x in xs {
                        f(black_box(*x));
                    }
                    best = best.min(t.elapsed().as_nanos() as f64 / xs.len() as f64);
                }
                best
            };
            let mut out = [0u8; TEXT_SIZE];
            println!(
                "{name:<14} loop {:.1}  mul {:.1}  digits {:.1}  +text17 {:.1}  write {:.1}",
                time(&mut |x| {
                    black_box(x);
                }),
                time(&mut |x| {
                    black_box(mul_to_odd(POW10[300], x.to_bits() >> 6));
                }),
                time(&mut |x| {
                    black_box(digits_f64(x.to_bits()));
                }),
                time(&mut |x| {
                    black_box(text17(digits_f64(x.to_bits())));
                }),
                time(&mut |x| {
                    black_box(write_double(x, &mut out));
                }),
            );
        }
    }
}
