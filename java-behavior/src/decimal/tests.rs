// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

use super::big::Big;
use super::pow10_table::{MIN_POW, POW10};
use super::shortest::{floor_log10_pow2, floor_log2_pow10};
use super::*;

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

fn d(x: f64) -> String {
    let mut s = String::new();
    double_to_string(x, &mut s);
    s
}

fn power(two: u32, ten: u32) -> Big {
    let mut b = Big::from_u64(1);
    b.mul_pow10(ten);
    b.shl(two);
    b
}

/// g = ceil(10^i / 2^e) with e = floor(log2 10^i) - 127, by exact integers.
#[test]
fn table_is_exact_ceiling() {
    for (j, g) in POW10.iter().enumerate() {
        let i = MIN_POW + j as i32;
        let e = floor_log2_pow10(i) - 127;
        assert!(*g >> 127 == 1);
        let scaled = |g: u128| {
            let mut b = Big::from_u64((g >> 64) as u64);
            b.shl(64);
            let mut b = b.add(&Big::from_u64(g as u64));
            b.shl(e.max(0) as u32);
            b.mul_pow10((-i).max(0) as u32);
            b
        };
        let target = power((-e).max(0) as u32, i.max(0) as u32);
        assert!(scaled(*g) >= target && scaled(*g - 1) < target, "entry {i}");
    }
}

#[test]
fn eight_digits() {
    for n in (0..100_000_000u32).step_by(7).chain(99_990_000..100_000_000).chain(0..20_000) {
        assert_eq!(super::text::ascii8(n).to_le_bytes(), format!("{n:08}").as_bytes());
    }
    // every pair of four digits, where the divisions happen
    for n in 0..10_000u32 {
        assert_eq!(super::text::ascii8(n * 10_001).to_le_bytes(), format!("{n:04}{n:04}").as_bytes());
    }
}

#[test]
fn logarithms() {
    for e in -1650..=1650i32 {
        let k = floor_log10_pow2(e);
        // 10^k <= 2^e < 10^(k+1)
        let two = |a: i32, b: i32| power(a.max(0) as u32, b.max(0) as u32);
        assert!(two(-e, k) <= two(e, -k) && two(e, -k - 1) < two(-e, k + 1), "{e}");
    }
    for e in -1233..=1233i32 {
        let k = floor_log2_pow10(e);
        let two = |a: i32, b: i32| power(a.max(0) as u32, b.max(0) as u32);
        assert!(two(k, -e) <= two(-k, e) && two(-k - 1, e) < two(k + 1, -e), "{e}");
    }
}

/// Texts recorded from the JVM (evidence of the probes P01 to P08, P20, P31, P40).
#[test]
fn recorded_texts() {
    for (bits, text) in [
        (1, "4.9E-324"),
        (2, "1.0E-323"),
        (3, "1.5E-323"),
        (0x14, "1.0E-322"),
        (0x15, "1.04E-322"),
        (0x10, "7.9E-323"),
        (0x4360000000000012, "3.6028797018964112E16"),
        (0x43b207d2a2204d50, "1.29923861128815002E18"),
        (0x45385b577fa544e5, "2.9445569085260214E25"),
        (0x4530000000000004, "1.9342813113834083E25"),
        (0x1400000000000000, "2.3763644578689498E-212"),
        (0x7be0000000000000, "4.8726570056999995E288"),
        (0x3f1d600000000000, "1.1205673217773438E-4"),
        (0x456e8ac7e28c0b5d, "2.953851871166464E26"),
    ] {
        assert_eq!(d(f64::from_bits(bits)), text);
    }
    assert_eq!(d(1e23), "9.999999999999999E22");
    assert_eq!(d(1e-3), "0.001");
    assert_eq!(d(9999999.0), "9999999.0");
    assert_eq!(d(1e7), "1.0E7");
    assert_eq!(d(-0.0), "-0.0");
    assert_eq!(d(f64::NEG_INFINITY), "-Infinity");
    assert_eq!(d(f64::NAN), "NaN");
    let mut s = String::new();
    float_to_string(f32::from_bits(0x4c8057d1), &mut s);
    s.push(' ');
    float_to_string(f32::from_bits(7), &mut s);
    assert_eq!(s, "6.7288712E7 9.8E-45");
}

#[test]
fn double_text_reads_back() {
    for i in 0..2_000_000u64 {
        let x = f64::from_bits(mix(i));
        if x.is_finite() {
            assert_eq!(d(x).parse::<f64>().map(f64::to_bits), Ok(x.to_bits()));
        }
    }
    for i in 0..200_000 {
        assert_eq!(d(f64::from_bits(i)).parse::<f64>().map(f64::to_bits), Ok(i));
    }
}

#[test]
fn number_formats() {
    let c = |p: &str, x: f64| {
        let mut s = String::new();
        DecimalFormat::from_pattern(p).unwrap().format_double(x, &mut s).unwrap();
        s
    };
    assert_eq!(c("#,##0.00", -1234567.891), "-1,234,567.89");
    assert_eq!(c("0.00%", 0.14499), "14.50%");
    assert_eq!(c("0.00", 0.125), "0.12");
    assert_eq!(c("0.00", 0.005), "0.01");
    assert_eq!(c("#.##", 0.25), "0.25");
    assert_eq!(
        (c("0.###", 5e-4), c("#,##0.###", 5e-4), c("#,##0.####", 5e-5)),
        ("0".into(), "0.001".into(), "0".into())
    );
    assert_eq!(c("0%", f64::INFINITY), "\u{221e}%");
    assert_eq!(c("0.00;(0.00)", -0.0), "(0.00)");
    assert_eq!((c("'%'0;%0", -5.0), c("'a'0;a0", -5.0), c("%0;%0", -5.0)), ("%5".into(), "-a5".into(), "-%500".into()));
    assert!(DecimalFormat::from_pattern("0.###E0").unwrap_err().unsupported);
    let mut f = DecimalFormat::default_instance();
    f.set_rounding_mode(RoundingMode::Unnecessary);
    f.set_maximum_fraction_digits(1);
    assert!(f.format_double(1.25, &mut String::new()).is_err());
    let mut s = String::new();
    DecimalFormat::percent_instance().format_long(i64::MIN, &mut s);
    assert_eq!(s, "-922,337,203,685,477,580,800%");
}

/// Extreme settings: the length is what the Javadoc limits allow, and nothing panics.
#[test]
fn no_panic_for_extreme_settings() {
    let specials = [
        0.0,
        -0.0,
        f64::MIN_POSITIVE,
        5e-324,
        f64::MAX,
        f64::MIN,
        f64::NAN,
        f64::INFINITY,
        0.5,
        9.5,
        999.5,
        1e22,
        0.99999,
    ];
    let settings = [0, 1, 2, 5, 17, 18, 19, 20, 21, 40, 60, 100, 339, 340, 341, 400, 1100];
    let values = || specials.iter().copied().chain((0..300).map(|i| f64::from_bits(mix(i))));
    let mut s = String::new();
    for p in settings {
        for conversion in *b"feEgG" {
            for width in [None, Some(0), Some(30), Some(1000)] {
                for group in [false, true] {
                    let flags = Flags {
                        group: group && !conversion.eq_ignore_ascii_case(&b'e'),
                        zero: width.is_some(),
                        ..Flags::default()
                    };
                    let spec = FormatSpec { conversion, precision: Some(p), width, flags };
                    for x in values() {
                        s.clear();
                        format_double(&spec, x, &mut s).unwrap();
                        assert!(s.len() >= width.unwrap_or(0) as usize);
                    }
                }
            }
        }
        for whole in settings {
            for mode in [RoundingMode::HalfEven, RoundingMode::Up, RoundingMode::Floor] {
                let mut f = DecimalFormat::default_instance();
                f.set_maximum_fraction_digits(p);
                f.set_minimum_fraction_digits(p / 2);
                f.set_minimum_integer_digits(whole);
                f.set_rounding_mode(mode);
                for x in values() {
                    s.clear();
                    f.format_double(x, &mut s).unwrap();
                    f.format_long(x.to_bits() as i64, &mut s);
                }
            }
        }
    }
}

#[test]
fn decimals() {
    let round = |x: f64, n: i32| Decimal::exact(x).unwrap().set_scale(n, RoundingMode::HalfUp).unwrap().to_f64();
    assert_eq!(round(1.005, 2), 1.0);
    assert_eq!(round(2.5, 0), 3.0);
    let v = |x: f64| Decimal::value_of(x).unwrap();
    assert_eq!(v(1e7).to_string(), "1.0E+7");
    assert_eq!(v(1e7).to_plain_string(), "10000000");
    assert_eq!(v(1e-7).to_plain_string(), "0.00000010");
    assert_eq!(v(0.1).add(&v(-0.1)).to_string(), "0.0");
    assert_eq!(v(999.96).round(2, RoundingMode::HalfUp).unwrap().to_string(), "1.0E+3");
    assert!(v(0.1) != v(0.10000000149011612));
    assert!(Decimal::value_of(f64::NAN).is_err());
    assert!(v(1.0).set_scale(MAX_SCALE + 1, RoundingMode::Down).is_err());
    assert_eq!(Decimal::exact(0.1).unwrap().scale(), 55);
}

/// The short way of module `quick` gives what the general way gives, for values around every kind of limit.
#[test]
fn short_way_agrees() {
    let mut patterns = Vec::new();
    for p in ["#,##0", "#,###", "#,##0.00", "#.##", "0.0000", "0.00%", "000000", "0,000.0#", "'x'0.0##;(0)", "0."] {
        patterns.push(DecimalFormat::from_pattern(p).unwrap());
    }
    let (mut a, mut b) = (String::new(), String::new());
    for i in 0..400_000u64 {
        let r = mix(i);
        let n = (r % 7) as i32;
        let near = ((r >> 8) % 100_000_000) as f64 / 2.0 / 10f64.powi(n);
        let x = match i % 4 {
            0 => f64::from_bits(near.to_bits() + (r >> 60)),
            1 => -(((r >> 8) % 1000) as f64) * 10f64.powi((r >> 20) as i32 % 12),
            2 => f64::from_bits((1023 - 30 + (r >> 50) % 70) << 52 | mix(r) >> 12),
            _ => ((r >> 8) % 5000) as f64 / ((r >> 30) % 5000 + 1) as f64,
        };
        for f in &patterns {
            a.clear();
            b.clear();
            f.format_double(x, &mut a).unwrap();
            f.format_double_general(x, &mut b).unwrap();
            assert_eq!(a, b, "{x:?}");
        }
    }
}

#[test]
fn both_sinks() {
    let spec = FormatSpec {
        conversion: b'f',
        precision: Some(3),
        width: Some(60),
        flags: Flags { group: true, zero: true, ..Flags::default() },
    };
    for i in 0..20_000 {
        let x = f64::from_bits(mix(i));
        let (mut s, mut v) = (String::from("a"), Vec::from("a"));
        double_to_string(x, &mut s);
        double_to_bytes(x, &mut v);
        float_to_string(x as f32, &mut s);
        float_to_bytes(x as f32, &mut v);
        format_double(&spec, x, &mut s).unwrap();
        format_double(&spec, x, &mut v).unwrap();
        for f in [DecimalFormat::percent_instance(), DecimalFormat::default_instance()] {
            f.format_double(x, &mut s).unwrap();
            f.format_double(x, &mut v).unwrap();
            f.format_long(i as i64 * 7919, &mut s);
            f.format_long(i as i64 * 7919, &mut v);
        }
        assert_eq!(s.as_bytes(), v);
    }
}
