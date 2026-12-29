// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Part C: `java.text.DecimalFormat` with the symbols of the locale `en_US` (rule C1: a `C` environment has the same).

use super::quick;
use super::rounding::{ArithmeticError, RoundingMode};
use super::shortest::{cmp_with_text, digits_f64, number_of_digits, Digits, TEN};
use super::sink::TextSink;
use super::text::{write_u64, Fixed};
use std::cmp::Ordering;

/// A pattern this crate does not format with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IllegalArgument {
    pub message: String,
    /// `false`: the JVM throws `java.lang.IllegalArgumentException` too (its message may differ).
    /// `true`: a feature this crate does not have, or a pattern outside the documented grammar; the JVM may accept it.
    pub unsupported: bool,
}

impl std::fmt::Display for IllegalArgument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for IllegalArgument {}

/// Limits of the Javadoc of `setMaximumFractionDigits` and `setMinimumIntegerDigits` for `double` and `long`.
const MAX_FRACTION: u32 = 340;
const MAX_WHOLE: u32 = 309;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecimalFormat {
    positive: Affixes,
    negative: Affixes,
    multiplier: u32,
    min_whole: u32,
    min_fraction: u32,
    max_fraction: u32,
    group: u32,
    grouping_used: bool,
    always_point: bool,
    mode: RoundingMode,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Affixes {
    prefix: String,
    suffix: String,
}

impl DecimalFormat {
    /// `new DecimalFormat(pattern)`.
    pub fn from_pattern(pattern: &str) -> Result<Self, IllegalArgument> {
        super::pattern::parse(pattern)
    }

    pub(crate) fn from_parts(parts: super::pattern::Parts) -> Self {
        DecimalFormat {
            positive: Affixes { prefix: parts.prefix, suffix: parts.suffix },
            negative: Affixes { prefix: parts.negative_prefix, suffix: parts.negative_suffix },
            multiplier: parts.multiplier,
            min_whole: parts.min_whole,
            min_fraction: parts.min_fraction,
            max_fraction: parts.max_fraction,
            group: parts.group,
            grouping_used: parts.group > 0,
            always_point: parts.always_point,
            mode: RoundingMode::HalfEven,
        }
    }

    fn simple(max_fraction: u32, multiplier: u32, suffix: &str) -> Self {
        DecimalFormat {
            positive: Affixes { prefix: String::new(), suffix: suffix.into() },
            negative: Affixes { prefix: "-".into(), suffix: suffix.into() },
            multiplier,
            min_whole: 1,
            min_fraction: 0,
            max_fraction,
            group: 3,
            grouping_used: true,
            always_point: false,
            mode: RoundingMode::HalfEven,
        }
    }

    /// `new DecimalFormat()`, `NumberFormat.getInstance()`, `NumberFormat.getNumberInstance()`.
    pub fn default_instance() -> Self {
        Self::simple(3, 1, "")
    }

    /// `NumberFormat.getIntegerInstance()`.
    pub fn integer_instance() -> Self {
        Self::simple(0, 1, "")
    }

    /// `NumberFormat.getPercentInstance()`.
    pub fn percent_instance() -> Self {
        Self::simple(0, 100, "%")
    }

    pub fn set_grouping_used(&mut self, on: bool) {
        self.grouping_used = on;
    }

    pub fn set_minimum_fraction_digits(&mut self, n: u32) {
        self.min_fraction = n;
        self.max_fraction = self.max_fraction.max(n);
    }

    pub fn set_maximum_fraction_digits(&mut self, n: u32) {
        self.max_fraction = n;
        self.min_fraction = self.min_fraction.min(n);
    }

    pub fn set_minimum_integer_digits(&mut self, n: u32) {
        self.min_whole = n;
    }

    pub fn set_rounding_mode(&mut self, mode: RoundingMode) {
        self.mode = mode;
    }

    /// `format(double)`. The error is the `ArithmeticException` of `RoundingMode.UNNECESSARY`.
    pub fn format_double<S: TextSink>(&self, x: f64, out: &mut S) -> Result<(), ArithmeticError> {
        if x.is_nan() {
            out.push_text("NaN"); // rule C2: without prefix and suffix
            return Ok(());
        }
        let negative = x.is_sign_negative(); // rule C2: also for -0.0
        let y = x.abs() * self.multiplier as f64; // rule C3: product in double arithmetic
        let affixes = if negative { &self.negative } else { &self.positive };
        if y.is_infinite() {
            out.push_text(&affixes.prefix);
            out.push_text("\u{221e}");
            out.push_text(&affixes.suffix);
            return Ok(());
        }
        if matches!(self.mode, RoundingMode::HalfEven | RoundingMode::HalfUp | RoundingMode::HalfDown)
            && (1..=6).contains(&self.min_whole.max((self.max_fraction == 0) as u32))
            && (self.group == 3 || !self.grouping_used)
        {
            if let Some(q) = quick::round(y, self.max_fraction) {
                let shape = quick::Shape {
                    fraction: self.max_fraction as usize,
                    min_fraction: self.min_fraction as usize,
                    min_whole: self.min_whole.max(1) as usize,
                    commas: self.grouping_used && self.group > 0,
                    always_point: self.always_point,
                };
                let dash = negative && affixes.prefix == "-";
                if !dash {
                    out.push_text(&affixes.prefix);
                }
                out.push_with(|buf| quick::text(dash, q, &shape, buf));
                out.push_text(&affixes.suffix);
                return Ok(());
            }
        }
        self.push_rounded(affixes, y, negative, out)
    }

    fn push_rounded(
        &self,
        affixes: &Affixes,
        y: f64,
        negative: bool,
        out: &mut impl TextSink,
    ) -> Result<(), ArithmeticError> {
        let d = if y == 0.0 { Digits { digits: 0, exp10: 0 } } else { self.round(y, negative)? };
        let mut buf = [0u8; 20];
        let n = if d.digits == 0 { 0 } else { number_of_digits(d.digits) };
        write_u64(d.digits, &mut buf[..n]);
        self.push(affixes, &buf[..n], n as i32 + d.exp10, out);
        Ok(())
    }

    /// The way without `quick`, for a finite value.
    #[cfg(test)]
    pub(crate) fn format_double_general(&self, x: f64, out: &mut String) -> Result<(), ArithmeticError> {
        let negative = x.is_sign_negative();
        self.push_rounded(
            if negative { &self.negative } else { &self.positive },
            x.abs() * self.multiplier as f64,
            negative,
            out,
        )
    }

    /// Rules C4 to C6.
    #[inline]
    fn round(&self, y: f64, negative: bool) -> Result<Digits, ArithmeticError> {
        let bits = y.to_bits();
        let d = digits_f64(bits);
        let place = -(self.max_fraction.min(MAX_FRACTION) as i32);
        let drop = place - d.exp10;
        if drop <= 0 {
            return Ok(d);
        }
        let unit = match TEN.get(drop as usize) {
            Some(unit) if d.digits * 10 >= *unit => *unit,
            _ => return Ok(Digits { digits: 0, exp10: 0 }), // rule C6: the first digit lies behind the first discarded place
        };
        let (q, r) = (d.digits / unit, d.digits % unit);
        if r == 0 {
            return Ok(Digits { digits: q, exp10: place });
        }
        let mut half = r.cmp(&(unit - r));
        if half == Ordering::Equal
            && matches!(self.mode, RoundingMode::HalfUp | RoundingMode::HalfDown | RoundingMode::HalfEven)
        {
            // Rule C5; and rule C5a: for a text "5.0E-..." the exact value is not looked at, but the default settings do.
            half = match (q == 0 && y < 1e-3 && !self.has_default_settings(), self.mode) {
                (false, _) => cmp_with_text(bits, d),
                (true, RoundingMode::HalfEven) => Ordering::Less,
                (true, _) => Ordering::Greater,
            };
        }
        match self.mode.rounds_up(half, q & 1 == 1, negative) {
            Some(up) => Ok(Digits { digits: q + up as u64, exp10: place }),
            None => {
                Err(ArithmeticError("Rounding needed with the rounding mode being set to RoundingMode.UNNECESSARY"))
            }
        }
    }

    /// The settings of `new DecimalFormat()`, prefix and suffix aside (probe P36).
    #[cold]
    fn has_default_settings(&self) -> bool {
        self.mode == RoundingMode::HalfEven
            && self.grouping_used
            && (self.group, self.min_whole, self.min_fraction, self.max_fraction) == (3, 1, 0, 3)
            && self.multiplier == 1
            && !self.always_point
    }

    /// `format(long)`.
    pub fn format_long<S: TextSink>(&self, x: i64, out: &mut S) {
        let n = x.unsigned_abs() as u128 * self.multiplier as u128;
        let mut buf = [0u8; 40];
        let affixes = if x < 0 { &self.negative } else { &self.positive };
        if n == 0 {
            return self.push(affixes, &[], 0, out);
        }
        const SPLIT: u128 = 1_000_000_000_000_000_000;
        let (high, low) = ((n / SPLIT) as u64, (n % SPLIT) as u64);
        let digits = if high == 0 {
            let len = number_of_digits(low);
            write_u64(low, &mut buf[..len]);
            &mut buf[..len]
        } else {
            let len = number_of_digits(high);
            buf[len..len + 18].fill(b'0');
            write_u64(high, &mut buf[..len]);
            write_u64(low, &mut buf[len..len + 18]);
            &mut buf[..len + 18]
        };
        let point = digits.len() as i32;
        self.push(affixes, digits, point, out)
    }

    /// Rule C7: `0.digits * 10^point`, already rounded. `digits` may end in zeros.
    #[inline]
    fn push(&self, affixes: &Affixes, digits: &[u8], point: i32, out: &mut impl TextSink) {
        let mut n = digits.len();
        while n > 0 && digits[n - 1] == b'0' {
            n -= 1;
        }
        let digits = &digits[..n];
        let point = if n == 0 { 0 } else { point };
        let used = (n as i32 - point).max(0) as u32; // fraction digits with content
        let fraction = used.max(self.min_fraction.min(MAX_FRACTION));
        let mut whole = (point.max(0) as u32).max(self.min_whole.min(MAX_WHOLE));
        if whole == 0 && fraction == 0 {
            whole = 1; // a lone zero is shown even if the pattern asks for no digit
        }
        let text = Fixed {
            digits,
            point,
            whole: whole as usize,
            fraction: fraction as usize,
            group: if self.grouping_used { self.group as usize } else { 0 },
            always_point: self.always_point,
        };
        out.push_text(&affixes.prefix);
        text.push(out);
        out.push_text(&affixes.suffix);
    }
}
