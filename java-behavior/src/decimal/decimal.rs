// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Part D: the part of `java.math.BigDecimal` that Picard uses.

use super::big::Big;
use super::rounding::{ArithmeticError, RoundingMode};
use super::shortest::{digits_f64, number_of_digits, Digits};
use std::cmp::Ordering;
use std::fmt;

/// `unscaled * 10^-scale`, with the scale Java gives it. Equality is that of `BigDecimal.equals`: 2.0 is not 2.00.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Decimal {
    negative: bool,
    unscaled: Big,
    scale: i32,
}

/// `java.lang.NumberFormatException` for NaN and the infinities, with its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberFormatError(pub &'static str);

impl fmt::Display for NumberFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for NumberFormatError {}

/// Largest scale and largest number of digits this type accepts; Java's limits lie far above.
pub const MAX_SCALE: i32 = 100_000;

impl Decimal {
    fn new(negative: bool, unscaled: Big, scale: i32) -> Decimal {
        Decimal { negative: negative && !unscaled.is_zero(), unscaled, scale }
    }

    /// `BigDecimal.valueOf(double)`: the number that `Double.toString` prints, with its count of fraction digits.
    pub fn value_of(x: f64) -> Result<Decimal, NumberFormatError> {
        if !x.is_finite() {
            return Err(NumberFormatError(if x.is_nan() {
                "Character N is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark."
            } else {
                "Character I is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark."
            }));
        }
        if x == 0.0 {
            return Ok(Decimal::new(false, Big::from_u64(0), 1));
        }
        let mut d = digits_f64(x.abs().to_bits());
        while d.digits.is_multiple_of(10) {
            d = Digits { digits: d.digits / 10, exp10: d.exp10 + 1 };
        }
        let n = number_of_digits(d.digits) as i32;
        let point = n + d.exp10;
        // Rule A1 decides how many fraction digits the text has, and so the scale.
        let scale = if point > -3 && point <= 7 { (-d.exp10).max(1) } else { (n - 1).max(1) - (point - 1) };
        let mut unscaled = Big::from_u64(d.digits);
        unscaled.mul_pow10((d.exp10 + scale).max(0) as u32);
        Ok(Decimal::new(x < 0.0, unscaled, scale))
    }

    /// `new BigDecimal(double)`: the exact value with the smallest scale that is not negative.
    pub fn exact(x: f64) -> Result<Decimal, NumberFormatError> {
        if !x.is_finite() {
            return Err(NumberFormatError("Infinite or NaN"));
        }
        if x == 0.0 {
            return Ok(Decimal::new(false, Big::from_u64(0), 0));
        }
        let bits = x.abs().to_bits();
        let field = (bits >> 52) as i32;
        let fraction = bits & ((1 << 52) - 1);
        let (mut c, mut q) = if field == 0 { (fraction, -1074) } else { (fraction | 1 << 52, field - 1075) };
        let zeros = (c.trailing_zeros() as i32).min((-q).max(0));
        c >>= zeros;
        q += zeros;
        let mut unscaled = Big::from_u64(c);
        if q >= 0 {
            unscaled.shl(q as u32);
        } else {
            unscaled.mul_pow5(-q as u32);
        }
        Ok(Decimal::new(x < 0.0, unscaled, (-q).max(0)))
    }

    pub fn scale(&self) -> i32 {
        self.scale
    }

    /// `precision()`: the number of digits, 1 for zero.
    pub fn precision(&self) -> usize {
        self.unscaled.to_decimal().len()
    }

    pub fn is_zero(&self) -> bool {
        self.unscaled.is_zero()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// Discards the last `n > 0` digits.
    fn discard(&self, n: u32, mode: RoundingMode) -> Result<Big, ArithmeticError> {
        let mut q = self.unscaled.clone();
        let mut sticky = false;
        let mut left = n - 1;
        while left > 0 && !q.is_zero() {
            let step = left.min(9);
            sticky |= q.div_small(10u32.pow(step)) != 0;
            left -= step;
        }
        let last = if left > 0 { 0 } else { q.div_small(10) };
        if last == 0 && !sticky {
            return Ok(q);
        }
        let half = last.cmp(&5).then(if sticky { Ordering::Greater } else { Ordering::Equal });
        match mode.rounds_up(half, q.is_odd(), self.negative) {
            Some(true) if q.is_zero() => Ok(Big::from_u64(1)),
            Some(true) => {
                q.mul_add(1, 1);
                Ok(q)
            }
            Some(false) => Ok(q),
            None => Err(ArithmeticError("Rounding necessary")),
        }
    }

    /// `setScale(int, RoundingMode)`.
    pub fn set_scale(&self, scale: i32, mode: RoundingMode) -> Result<Decimal, ArithmeticError> {
        if scale.abs() > MAX_SCALE {
            return Err(ArithmeticError("scale out of the supported range"));
        }
        let unscaled = match scale.cmp(&self.scale) {
            Ordering::Equal => self.unscaled.clone(),
            Ordering::Greater => {
                let mut u = self.unscaled.clone();
                u.mul_pow10((scale - self.scale) as u32);
                u
            }
            Ordering::Less => self.discard((self.scale - scale) as u32, mode)?,
        };
        Ok(Decimal::new(self.negative, unscaled, scale))
    }

    /// `round(new MathContext(precision, mode))`; precision 0 changes nothing.
    pub fn round(&self, precision: u32, mode: RoundingMode) -> Result<Decimal, ArithmeticError> {
        let mut d = self.clone();
        // A carry (99.9 to 100) gives one digit too many; the second turn removes the zero.
        loop {
            let digits = d.precision() as u32;
            if precision == 0 || digits <= precision {
                return Ok(d);
            }
            let drop = digits - precision;
            d = Decimal::new(d.negative, d.discard(drop, mode)?, d.scale - drop as i32);
        }
    }

    /// `add(BigDecimal)`: exact, with the larger scale.
    pub fn add(&self, other: &Decimal) -> Decimal {
        let scale = self.scale.max(other.scale);
        let align = |d: &Decimal| {
            let mut u = d.unscaled.clone();
            u.mul_pow10((scale - d.scale) as u32);
            u
        };
        let (a, b) = (align(self), align(other));
        if self.negative == other.negative {
            Decimal::new(self.negative, a.add(&b), scale)
        } else if a >= b {
            Decimal::new(self.negative, a.sub(&b), scale)
        } else {
            Decimal::new(other.negative, b.sub(&a), scale)
        }
    }

    /// `doubleValue()`: the nearest double, ties to even.
    pub fn to_f64(&self) -> f64 {
        let text =
            format!("{}{}e{}", if self.negative { "-" } else { "" }, self.unscaled.to_decimal(), -(self.scale as i64));
        text.parse().unwrap_or(f64::NAN) // the text is always a number
    }

    /// `toPlainString()`.
    pub fn to_plain_string(&self) -> String {
        let mut s = String::new();
        if self.negative {
            s.push('-');
        }
        self.push_plain(&self.unscaled.to_decimal(), &mut s);
        s
    }

    fn push_plain(&self, digits: &str, s: &mut String) {
        if self.scale <= 0 {
            s.push_str(digits);
            if !self.is_zero() {
                s.extend(std::iter::repeat_n('0', self.scale.unsigned_abs() as usize));
            }
            return;
        }
        let scale = self.scale as usize;
        if digits.len() > scale {
            s.push_str(&digits[..digits.len() - scale]);
            s.push('.');
            s.push_str(&digits[digits.len() - scale..]);
        } else {
            s.push_str("0.");
            s.extend(std::iter::repeat_n('0', scale - digits.len()));
            s.push_str(digits);
        }
    }
}

/// `toString()`, after the canonical form in the Javadoc of `BigDecimal.toString`.
impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digits = self.unscaled.to_decimal();
        let mut s = String::with_capacity(digits.len() + 16);
        if self.negative {
            s.push('-');
        }
        let exponent = digits.len() as i64 - 1 - self.scale as i64;
        if self.scale >= 0 && exponent >= -6 {
            self.push_plain(&digits, &mut s);
        } else {
            s.push_str(&digits[..1]);
            if digits.len() > 1 {
                s.push('.');
                s.push_str(&digits[1..]);
            }
            if exponent != 0 {
                s.push_str(&format!("E{exponent:+}"));
            }
        }
        f.write_str(&s)
    }
}
