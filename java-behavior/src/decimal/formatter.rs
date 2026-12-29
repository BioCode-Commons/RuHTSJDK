// Clean-room unit 06: decimal text of float and double.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/decimal.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 06.

//! Part B: the conversions `%f`, `%e`, `%E`, `%g`, `%G` of `java.util.Formatter` for `double` and `float`.

use super::quick;
use super::shortest::{digits_f64, number_of_digits, Digits, TEN};
use super::sink::{TextSink, ROOM};
use super::text::{push_repeated, write_u64, Fixed};

/// The flags `-`, `+`, `0`, `,`, space and `(`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub left: bool,
    pub plus: bool,
    pub zero: bool,
    pub group: bool,
    pub space: bool,
    pub paren: bool,
}

/// One `%`-conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatSpec {
    /// `b'f'`, `b'e'`, `b'E'`, `b'g'` or `b'G'`.
    pub conversion: u8,
    pub precision: Option<u32>,
    pub width: Option<u32>,
    pub flags: Flags,
}

/// The exceptions of `java.util.Formatter` for a specification of this kind; `Display` gives `getMessage()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// `java.util.UnknownFormatConversionException`
    UnknownConversion(char),
    /// `java.util.MissingFormatWidthException`, with the specification
    MissingWidth(String),
    /// `java.util.IllegalFormatFlagsException`, with the flags
    IllegalFlags(String),
    /// `java.util.FormatFlagsConversionMismatchException`
    FlagMismatch { flags: String, conversion: char },
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FormatError::UnknownConversion(c) => write!(f, "Conversion = '{c}'"),
            FormatError::MissingWidth(spec) => f.write_str(spec),
            FormatError::IllegalFlags(flags) => write!(f, "Flags = '{flags}'"),
            FormatError::FlagMismatch { flags, conversion } => write!(f, "Conversion = {conversion}, Flags = {flags}"),
        }
    }
}

impl std::error::Error for FormatError {}

impl Flags {
    fn text(&self) -> String {
        let all = [
            (self.left, '-'),
            (self.plus, '+'),
            (self.space, ' '),
            (self.zero, '0'),
            (self.group, ','),
            (self.paren, '('),
        ];
        all.iter().filter(|f| f.0).map(|f| f.1).collect()
    }
}

impl FormatSpec {
    /// Rule B7: what the JVM rejects, in its order of tests.
    fn check(&self) -> Result<(), FormatError> {
        let f = &self.flags;
        if !matches!(self.conversion, b'f' | b'e' | b'E' | b'g' | b'G') {
            return Err(FormatError::UnknownConversion(self.conversion as char));
        }
        if self.width.is_none() && (f.left || f.zero) {
            let precision = self.precision.map(|p| format!(".{p}")).unwrap_or_default();
            return Err(FormatError::MissingWidth(format!("%{}{precision}{}", f.text(), self.conversion as char)));
        }
        if (f.plus && f.space) || (f.left && f.zero) {
            let mut flags = f.text();
            if self.conversion.is_ascii_uppercase() {
                flags.insert(f.left as usize, '^'); // the JVM shows the upper-case request behind '-'
            }
            return Err(FormatError::IllegalFlags(flags));
        }
        if f.group && matches!(self.conversion, b'e' | b'E') {
            return Err(FormatError::FlagMismatch { flags: ",".into(), conversion: 'e' });
        }
        Ok(())
    }
}

/// Rule B2: half up on the digits of the text, at the place 10^place.
#[inline]
fn round_half_up(d: Digits, place: i32) -> Digits {
    let drop = place - d.exp10;
    if drop <= 0 {
        return d;
    }
    let unit = match TEN.get(drop as usize) {
        Some(unit) => *unit,
        None => return Digits { digits: 0, exp10: place },
    };
    let (q, r) = (d.digits / unit, d.digits % unit);
    Digits { digits: q + (r >= unit - r) as u64, exp10: place }
}

/// Appends what `String.format` gives for `x` and this specification to a `String` or `Vec<u8>`.
pub fn format_double<S: TextSink>(spec: &FormatSpec, x: f64, out: &mut S) -> Result<(), FormatError> {
    spec.check()?;
    let bits = x.to_bits();
    let upper = spec.conversion.is_ascii_uppercase();
    let negative = bits >> 63 != 0;
    if !x.is_finite() {
        // Rule B6: no zeros for padding; NaN has no sign.
        let word = match (x.is_nan(), upper) {
            (true, false) => "NaN",
            (true, true) => "NAN",
            (false, false) => "Infinity",
            (false, true) => "INFINITY",
        };
        let mut flags = spec.flags;
        flags.zero = false;
        if x.is_nan() {
            (flags.plus, flags.space, flags.paren) = (false, false, false);
        }
        decorate(spec.width, flags, negative && !x.is_nan(), word.len(), out, |out| out.push_text(word));
        return Ok(());
    }
    if spec.conversion == b'f' {
        if let Some(q) = quick::round(x.abs(), spec.precision.unwrap_or(6)) {
            let fraction = spec.precision.unwrap_or(6) as usize;
            let shape = quick::Shape {
                fraction,
                min_fraction: fraction,
                min_whole: 1,
                commas: spec.flags.group,
                always_point: false,
            };
            if spec.width.is_none() && !(spec.flags.plus | spec.flags.space | spec.flags.paren) {
                out.push_with(|buf| quick::text(negative, q, &shape, buf));
            } else {
                let mut text = [b' '; ROOM];
                let len = quick::text(false, q, &shape, &mut text);
                decorate(spec.width, spec.flags, negative, len, out, |out| {
                    out.push_with(|buf| {
                        *buf = text;
                        len
                    })
                });
            }
            return Ok(());
        }
    }
    let d = if x == 0.0 { Digits { digits: 0, exp10: 0 } } else { digits_f64(bits & !(1 << 63)) };
    let precision = spec.precision.unwrap_or(6).min(1 << 30) as i32;
    match spec.conversion {
        b'f' => push_fixed(spec, negative, round_half_up(d, -precision), precision, out),
        b'e' | b'E' => push_scientific(spec, negative, d, precision, out),
        _ => {
            // Rule B5
            let precision = precision.max(1);
            if d.digits == 0 {
                push_fixed(spec, negative, d, precision - 1, out);
                return Ok(());
            }
            let point = number_of_digits(d.digits) as i32 + d.exp10;
            let r = round_half_up(d, point - precision);
            let point = number_of_digits(r.digits) as i32 + r.exp10;
            if point > -4 && point <= precision {
                push_fixed(spec, negative, r, precision - point, out);
            } else {
                push_scientific(spec, negative, d, precision - 1, out);
            }
        }
    }
    Ok(())
}

/// As [`format_double`]: Java widens the `float` (rule B1).
pub fn format_float<S: TextSink>(spec: &FormatSpec, x: f32, out: &mut S) -> Result<(), FormatError> {
    format_double(spec, x as f64, out)
}

/// Rule B4: sign, parentheses, padding around a body of `len` characters.
#[inline]
fn decorate<S: TextSink>(
    width: Option<u32>,
    flags: Flags,
    negative: bool,
    len: usize,
    out: &mut S,
    body: impl FnOnce(&mut S),
) {
    let sign = match (negative, flags.paren, flags.plus, flags.space) {
        (true, true, _, _) => "(",
        (true, false, _, _) => "-",
        (false, _, true, _) => "+",
        (false, _, false, true) => " ",
        _ => "",
    };
    let close = negative && flags.paren;
    let pad = (width.unwrap_or(0) as usize).saturating_sub(len + sign.len() + close as usize);
    if !flags.left && !flags.zero {
        push_repeated(b' ', pad, out);
    }
    out.push_text(sign);
    if flags.zero {
        push_repeated(b'0', pad, out);
    }
    body(out);
    if close {
        out.push_text(")");
    }
    if flags.left {
        push_repeated(b' ', pad, out);
    }
}

#[inline]
fn push_fixed(spec: &FormatSpec, negative: bool, d: Digits, fraction: i32, out: &mut impl TextSink) {
    let mut buf = [0u8; 20];
    let n = if d.digits == 0 { 0 } else { number_of_digits(d.digits) };
    write_u64(d.digits, &mut buf[..n]);
    let point = if n == 0 { 0 } else { n as i32 + d.exp10 };
    // Digits behind the last place shown can only be zeros: with %g a carry turned 9.9 into 10.
    let shown = n.min((point + fraction).max(0) as usize);
    let text = Fixed {
        digits: &buf[..shown],
        point,
        whole: point.max(1) as usize,
        fraction: fraction as usize,
        group: if spec.flags.group { 3 } else { 0 },
        always_point: false,
    };
    decorate(spec.width, spec.flags, negative, text.len(), out, |out| text.push(out));
}

/// Rule B3: one digit, the fraction, the exponent with a sign and at least two digits.
fn push_scientific(spec: &FormatSpec, negative: bool, d: Digits, precision: i32, out: &mut impl TextSink) {
    let point = if d.digits == 0 { 1 } else { number_of_digits(d.digits) as i32 + d.exp10 };
    let r = round_half_up(d, point - 1 - precision);
    let n = if r.digits == 0 { 0 } else { number_of_digits(r.digits) };
    let exponent = if n == 0 { 0 } else { n as i32 + r.exp10 - 1 };
    let mut digits = [0u8; 20];
    write_u64(r.digits, &mut digits[..n]);
    // As above: a digit too many is a zero.
    let shown = n.min(precision as usize + 1);
    let mut tail = [b'0'; 5];
    tail[0] = if spec.conversion.is_ascii_uppercase() { b'E' } else { b'e' };
    tail[1] = if exponent < 0 { b'-' } else { b'+' };
    let e = exponent.unsigned_abs() as u64;
    let tail_len = if e < 100 { 4 } else { 5 };
    write_u64(e, &mut tail[2..tail_len]);
    let text = Fixed {
        digits: &digits[..shown],
        point: 1,
        whole: 1,
        fraction: precision as usize,
        group: 0,
        always_point: false,
    };
    decorate(spec.width, spec.flags, negative, text.len() + tail_len, out, |out| {
        text.push(out);
        out.push_with(|buf| {
            buf[..5].copy_from_slice(&tail);
            tail_len
        });
    });
}
