/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Native metrics conversion using US number symbols and a fixed time zone.
//! The default zone is UTC. Date values are signed Unix epoch milliseconds.
#![allow(non_snake_case)]
use super::{
    date_parser::{date_parts, midnight},
    InvalidDateException, Iso8601Date, StringUtil,
};
use std::{borrow::Cow, path::PathBuf};

/// Typed alternative to the Java format(Object) overload. Use Object for a
/// custom object's existing string representation and Enum for its name.
#[derive(Debug, Clone, PartialEq)]
pub enum FormatValue {
    Null,
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Boolean(bool),
    Char(char),
    Enum(String),
    String(String),
    File(PathBuf),
    Date(i64),
    Iso8601Date(Iso8601Date),
    Object(String),
}
macro_rules! from_value {
    ($t:ty, $v:ident) => {
        impl From<$t> for FormatValue {
            fn from(value: $t) -> Self {
                Self::$v(value)
            }
        }
    };
}
from_value!(i16, Short);
from_value!(i32, Int);
from_value!(i64, Long);
from_value!(f32, Float);
from_value!(f64, Double);
from_value!(bool, Boolean);
from_value!(char, Char);
from_value!(String, String);
from_value!(PathBuf, File);
from_value!(Iso8601Date, Iso8601Date);
impl From<&str> for FormatValue {
    fn from(s: &str) -> Self {
        Self::String(s.to_owned())
    }
}

/// The Java runtime class passed to parseObject. Enum constants use their
/// declared names, independent of any custom string representations.
#[derive(Debug, Clone, Copy)]
pub enum FormatType<'a> {
    Short,
    Int,
    Long,
    Float,
    Double,
    Boolean,
    Byte,
    Char,
    Date,
    Iso8601Date,
    File,
    Enum {
        name: &'a str,
        constants: &'a [&'a str],
    },
    String,
    Other(&'a str),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FormatUtil {
    zone_minutes: i32,
}

impl FormatUtil {
    pub const DECIMAL_DIGITS_TO_PRINT: i32 = 6;
    pub const fn new() -> Self {
        Self { zone_minutes: 0 }
    }
    pub const fn withTimezoneOffset(minutes_east: i32) -> Self {
        Self {
            zone_minutes: minutes_east,
        }
    }

    pub fn format(&self, value: &FormatValue) -> String {
        match value {
            FormatValue::Null => String::new(),
            FormatValue::Short(v) => self.formatShort(*v),
            FormatValue::Int(v) => self.formatInt(*v),
            FormatValue::Long(v) => self.formatLong(*v),
            FormatValue::Float(v) => self.formatFloat(*v),
            FormatValue::Double(v) => self.formatDouble(*v),
            FormatValue::Boolean(v) => self.formatBoolean(*v).to_owned(),
            FormatValue::Char(v) => self.formatChar(*v),
            FormatValue::Date(v) => self.formatDate(*v),
            FormatValue::Iso8601Date(v) => self.formatIso8601Date(v),
            FormatValue::File(path) => path.to_string_lossy().into_owned(),
            FormatValue::String(s) | FormatValue::Object(s) | FormatValue::Enum(s) => s.clone(),
        }
    }
    pub fn formatShort(&self, value: i16) -> String {
        value.to_string()
    }
    pub fn formatInt(&self, value: i32) -> String {
        value.to_string()
    }
    pub fn formatLong(&self, value: i64) -> String {
        value.to_string()
    }
    pub fn formatFloat(&self, value: f32) -> String {
        self.formatDouble(f64::from(value))
    }
    pub fn formatDouble(&self, value: f64) -> String {
        if value.is_nan() || value == f64::INFINITY {
            return "?".into();
        }
        if value == f64::NEG_INFINITY {
            return "-?".into();
        }
        if value.abs() >= (1u64 << 33) as f64 {
            let mut text = large_decimal(value.abs());
            if value.is_sign_negative() {
                text.insert(0, '-');
            }
            return text;
        }
        // Java evaluates the leading 5 in 5.0E-7 before discarding its
        // trailing zero when rounding to the first displayed millionth.
        if value.abs() == 0.0000005 {
            return if value.is_sign_negative() {
                "-0.000001"
            } else {
                "0.000001"
            }
            .into();
        }
        // A binary64 number exactly halfway between two millionths must be
        // an odd multiple of 1/128. Resolve these ties toward zero.
        let scaled = value.abs() * 128.0;
        let mut text = if scaled.fract() == 0.0 && scaled as u64 & 1 == 1 {
            let units = (scaled as u128 * 15_625) / 2;
            let sign = if value.is_sign_negative() { "-" } else { "" };
            format!("{sign}{}.{:06}", units / 1_000_000, units % 1_000_000)
        } else {
            format!("{value:.6}")
        };
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
        text
    }
    pub fn formatChar(&self, value: char) -> String {
        value.to_string()
    }
    pub fn formatBoolean(&self, value: bool) -> &'static str {
        if value {
            "Y"
        } else {
            "N"
        }
    }
    pub fn formatEnum(&self, name: &str) -> String {
        name.to_owned()
    }
    pub fn formatDate(&self, milliseconds: i64) -> String {
        let [year, month, day, _, _, _, _] =
            date_parts(milliseconds.wrapping_add(i64::from(self.zone_minutes) * 60_000));
        format!("{year:04}-{month:02}-{day:02}")
    }
    pub fn formatIso8601Date(&self, value: &Iso8601Date) -> String {
        value.toString()
    }

    pub fn parseShort(&self, s: &str) -> Result<i16, String> {
        i16::try_from(self.parseInt(s)?)
            .map_err(|_| format!("Value out of range. Value:\"{s}\" Radix:10"))
    }
    pub fn parseInt(&self, s: &str) -> Result<i32, String> {
        digits(s).parse().map_err(|_| invalid(s))
    }
    pub fn parseLong(&self, s: &str) -> Result<i64, String> {
        digits(s).parse().map_err(|_| invalid(s))
    }
    pub fn parseFloat(&self, s: &str) -> Result<f32, String> {
        let token = float_token(s)?;
        if let Some((hex, negative)) = hexadecimal(token) {
            return hex_bits(hex, negative, 23, 8)
                .map(|b| f32::from_bits(b as u32))
                .ok_or_else(|| invalid(s));
        }
        token.parse().map_err(|_| invalid(s))
    }
    pub fn parseDouble(&self, s: &str) -> Result<f64, String> {
        let token = float_token(s)?;
        if let Some((hex, negative)) = hexadecimal(token) {
            return hex_bits(hex, negative, 52, 11)
                .map(f64::from_bits)
                .ok_or_else(|| invalid(s));
        }
        token.parse().map_err(|_| invalid(s))
    }
    pub fn parseEnum(
        &self,
        s: &str,
        type_name: &str,
        constants: &[&str],
    ) -> Result<String, String> {
        if constants.contains(&s) {
            Ok(s.to_owned())
        } else {
            Err(format!("No enum constant {type_name}.{s}"))
        }
    }
    /// SimpleDateFormat accepts variable-width, lenient date fields and can
    /// stop parsing immediately after the day, leaving trailing text unused.
    pub fn parseDate(&self, s: &str) -> Result<i64, String> {
        fn part(s: &str) -> Option<(i64, &str)> {
            let s = s.trim_start_matches([' ', '\t']);
            let unsigned = s.strip_prefix('-').unwrap_or(s);
            let n = unsigned.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 {
                return None;
            }
            let size = s.len() - unsigned.len() + n;
            let value = s[..size].parse::<i64>().ok()? as i32;
            Some((i64::from(value), &s[size..]))
        }
        let error = || format!("Could not parse value as date: {s}");
        let normalized = digits(s);
        let (y, tail) = part(&normalized).ok_or_else(error)?;
        let (m, tail) = part(tail.strip_prefix('-').ok_or_else(error)?).ok_or_else(error)?;
        let (d, _) = part(tail.strip_prefix('-').ok_or_else(error)?).ok_or_else(error)?;
        Ok(midnight(y, m, d).wrapping_sub(i64::from(self.zone_minutes) * 60_000))
    }
    pub fn parseIso8601Date(&self, s: &str) -> Result<Iso8601Date, InvalidDateException> {
        Iso8601Date::new(s).map(|d| d.withTimezoneOffset(self.zone_minutes))
    }
    pub fn parseBoolean(&self, s: Option<&str>) -> bool {
        matches!(
            s.and_then(|x| x.as_bytes().first().copied()),
            Some(b'y' | b'Y')
        )
    }
    pub fn parseChar(&self, s: Option<&str>) -> Result<char, String> {
        let s = s.ok_or_else(|| "Cannot parse null string into char".to_owned())?;
        s.chars()
            .next()
            .filter(|_| s.encode_utf16().count() == 1)
            .ok_or_else(|| format!("Cannot parse string into char because length != 1 : {s}"))
    }
    pub fn parseObject(&self, s: &str, kind: FormatType<'_>) -> Result<FormatValue, String> {
        use FormatValue as V;
        Ok(match kind {
            FormatType::Short => V::Short(self.parseShort(s)?),
            FormatType::Int | FormatType::Byte => V::Int(self.parseInt(s)?),
            FormatType::Long => V::Long(self.parseLong(s)?),
            FormatType::Float => V::Float(self.parseFloat(s)?),
            FormatType::Double => V::Double(self.parseDouble(s)?),
            FormatType::Boolean => V::Boolean(self.parseBoolean(Some(s))),
            FormatType::Char => V::Char(self.parseChar(Some(s))?),
            FormatType::Date => V::Date(self.parseDate(s)?),
            FormatType::Iso8601Date => {
                V::Iso8601Date(self.parseIso8601Date(s).map_err(|e| e.to_string())?)
            }
            FormatType::Enum { name, constants } => V::Enum(self.parseEnum(s, name, constants)?),
            FormatType::String => V::String(s.to_owned()),
            FormatType::File => {
                // java.io.File on Unix collapses duplicate and trailing slashes.
                let mut value = String::new();
                for ch in s.chars() {
                    if ch != '/' || !value.ends_with('/') {
                        value.push(ch);
                    }
                }
                if value.len() > 1 && value.ends_with('/') {
                    value.pop();
                }
                V::File(PathBuf::from(value))
            }
            FormatType::Other(name) => {
                return Err(format!("Don't know how to convert a String to a {name}"))
            }
        })
    }
}

fn invalid(s: &str) -> String {
    format!("For input string: \"{s}\"")
}

// Integer.parseInt and parseLong accept Unicode decimal digits from the BMP.
fn digits(s: &str) -> Cow<'_, str> {
    if s.is_ascii() {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .map(|c| {
                if c.is_ascii() {
                    c
                } else {
                    StringUtil::fromHexDigit(c)
                        .ok()
                        .filter(|&v| v < 10)
                        .map_or(c, |v| char::from(b'0' + v))
                }
            })
            .collect(),
    )
}

fn float_token(s: &str) -> Result<&str, String> {
    if matches!(s, "?" | "-?") {
        return Ok("NaN");
    }
    let token = s.trim_matches(|c| c <= ' ');
    if token.is_empty() {
        return Err("empty String".to_owned());
    }
    if matches!(token, "NaN" | "+NaN" | "-NaN") {
        return Ok("NaN");
    }
    if matches!(token, "Infinity" | "+Infinity" | "-Infinity") {
        return Ok(token);
    }
    // The JDK decimal scanner reports a second decimal point as soon
    // as it sees it. A later invalid character does not mask that error.
    let unsigned = token.strip_prefix(['+', '-']).unwrap_or(token);
    let mut point = false;
    for byte in unsigned.bytes() {
        match byte {
            b'0'..=b'9' => {}
            b'.' if point => return Err("multiple points".to_owned()),
            b'.' => point = true,
            _ => break,
        }
    }
    let value = token.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(token);
    if hexadecimal(value).is_none()
        && !value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'e' | b'E' | b'.' | b'+' | b'-'))
    {
        return Err(invalid(token));
    }
    Ok(value)
}

fn hexadecimal(token: &str) -> Option<(&str, bool)> {
    let value = token.strip_prefix(['+', '-']).unwrap_or(token);
    Some((
        value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))?,
        token.starts_with('-'),
    ))
}

// Round a hexadecimal significand directly to binary32 or binary64. Keeping
// a sticky bit beyond 64 significant bits avoids double rounding for float.
fn hex_bits(token: &str, negative: bool, fraction: u32, exponent: u32) -> Option<u64> {
    let (significand, power) = token.split_once(['p', 'P'])?;
    let digits = power.strip_prefix(['+', '-']).unwrap_or(power);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let power = power.parse::<i32>().unwrap_or(if power.starts_with('-') {
        i32::MIN
    } else {
        i32::MAX
    });
    let mut leading = 0i64;
    let mut point = None;
    let mut count = 0i64;
    let mut kept = 0i64;
    let mut mantissa = 0u64;
    let mut sticky = false;
    for c in significand.chars() {
        if c == '.' && point.is_none() {
            point = Some(count);
            continue;
        }
        let d = u64::from(c.to_digit(16)?);
        count += 1;
        if mantissa == 0 && d == 0 {
            leading += 1;
        } else if kept < 16 {
            mantissa = (mantissa << 4) | d;
            kept += 1;
        } else {
            sticky |= d != 0;
        }
    }
    if count == 0 {
        return None;
    }
    let sign = u64::from(negative) << (fraction + exponent);
    if mantissa == 0 {
        return Some(sign);
    }
    let bias = (1i64 << (exponent - 1)) - 1;
    let min = 1 - bias;
    let top = 63 - i64::from(mantissa.leading_zeros());
    let e = i64::from(power) + 4 * (point.unwrap_or(count) - leading - kept) + top;
    if e > bias {
        return Some(sign | (((1u64 << exponent) - 1) << fraction));
    }
    let shift = top - i64::from(fraction) + (min - e).max(0);
    let rounded = if shift <= 0 {
        mantissa << -shift
    } else if shift > 64 {
        0
    } else {
        let half = 1u64 << (shift - 1);
        let lower = mantissa.checked_shr(shift as u32).unwrap_or(0);
        let round =
            mantissa & half != 0 && (sticky || mantissa & (half - 1) != 0 || lower & 1 != 0);
        lower + u64::from(round)
    };
    Some(sign | ((((e.max(min) + bias - 1) as u64) << fraction) + rounded))
}

// At 2^33 the spacing between binary64 values exceeds one millionth.
// Java 17's decimal digits then fit within the six-place limit, so printing
// six places from the exact binary fraction would expose spurious digits.
fn large_decimal(x: f64) -> String {
    let bits = x.to_bits();
    let exponent = (bits >> 52) as i32 - 1023;
    let fraction = bits & ((1_u64 << 52) - 1);
    if exponent <= 62 && x.fract() == 0.0 {
        // The signed-long conversion discards whole decimal places based
        // on a quarter of the binary spacing, then rounds the remainder.
        let quarter = 1_u64 << (exponent - 54).max(0);
        let unit = 10_u64.pow(quarter.ilog10());
        return ((x as u64 + unit / 2) / unit * unit).to_string();
    }
    if exponent >= 136 {
        // At least 41 integer digits and at most 17 significant digits
        // imply 24 trailing zeros. A binary midpoint cannot be divisible
        // by 5^24 since its odd part has at most 54 bits. Only powers of
        // two still need Java's symmetric treatment of unequal gaps.
        return if fraction == 0 {
            power_of_two_decimal(x)
        } else {
            x.to_string()
        };
    }

    // Scale the exact value and half-spacing into the same units as the
    // leading decimal digit. The smaller gap bounds both sides at 2^n.
    let significand = fraction | (1_u64 << 52);
    let extra = i32::from(fraction == 0);
    // JDK 17 estimates the decimal exponent by linearizing log10 at
    // 1.5. The estimate determines which signed arithmetic path it takes.
    let normalized = f64::from_bits((1023_u64 << 52) | fraction);
    let mut place = ((normalized - 1.5) * 0.289529654
        + 0.176091259
        + f64::from(exponent) * std::f64::consts::LOG10_2)
        .floor() as i32;
    let shift = exponent - 53 - extra - place;
    let mut margin = 1_u128 << shift.max(0);
    let divisor = 5_u128.pow(place as u32) << (-shift).max(0);
    let mut rem = (u128::from(significand) << (1 + extra)) * margin;
    let mut digits = 0_u64;
    loop {
        digits = digits * 10 + (rem / divisor) as u64;
        rem %= divisor;
        let lower = rem < margin;
        // Java's signed-long loop tests 10*(remainder + margin) before
        // comparing to the upper bound. A signed overflow changes the test.
        let limit = i64::MAX as u128 / 10;
        let upper = if divisor <= limit {
            margin > limit || (rem + margin <= limit && divisor - rem < margin)
        } else {
            divisor - rem <= margin
        };
        if lower || upper {
            if upper && (!lower || 2 * rem > divisor || (2 * rem == divisor && digits % 2 == 1)) {
                digits += 1;
            }
            let mut text = digits.to_string();
            if place < 0 {
                text.insert(text.len() - (-place) as usize, '.');
            } else {
                text.extend(std::iter::repeat_n('0', place as usize));
            }
            return text;
        }
        place -= 1;
        rem *= 10;
        margin *= 10;
    }
}

// For an exact power at or above 2^136 the half-spacing to its predecessor is
// 2^(exponent-54). Compare decimal tails as integers to avoid overflowing
// fixed-width arithmetic. At most 17 leading digits are needed.
fn power_of_two_decimal(x: f64) -> String {
    let exact = format!("{x:.0}");
    let radius = format!("{:.0}", x / (1_u64 << 54) as f64);
    let mut complement: Vec<u8> = exact.bytes().map(|b| b'9' - b + b'0').collect();
    // The last digit of a positive integral power of two is never zero.
    *complement.last_mut().unwrap() += 1;
    for n in 1..=17 {
        let up = exact.as_bytes()[n] >= b'5';
        let tail = if up {
            &complement[n..]
        } else {
            &exact.as_bytes()[n..]
        };
        let start = tail.iter().position(|&b| b != b'0').unwrap_or(tail.len());
        let error = &tail[start..];
        if (error.len(), error) < (radius.len(), radius.as_bytes()) {
            let mut text = (exact[..n].parse::<u64>().unwrap() + u64::from(up)).to_string();
            text.extend(std::iter::repeat_n('0', tail.len()));
            return text;
        }
    }
    exact
}
