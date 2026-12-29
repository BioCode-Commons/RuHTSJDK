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

//! Native metrics conversion using US number symbols and the default time zone of
//! `Iso8601Date`, or a fixed one. Date values are signed Unix epoch milliseconds.
#![allow(non_snake_case)]
use super::{
    date_parser::{date_parts, midnight},
    InvalidDateException, Iso8601Date, StringUtil,
};
use crate::htsjdk::samtools::util::java_trim;
use java_behavior::decimal::{DecimalFormat, RoundingMode};
use std::{borrow::Cow, path::PathBuf, sync::LazyLock};

/// `NumberFormat.getNumberInstance()` as the constructor sets it up.
static FLOAT_FORMAT: LazyLock<DecimalFormat> = LazyLock::new(|| {
    let mut format = DecimalFormat::default_instance();
    format.set_grouping_used(false);
    format.set_maximum_fraction_digits(FormatUtil::DECIMAL_DIGITS_TO_PRINT as u32);
    format.set_rounding_mode(RoundingMode::HalfDown);
    format
});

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
    zone_minutes: Option<i32>,
}

impl FormatUtil {
    pub const DECIMAL_DIGITS_TO_PRINT: i32 = 6;
    pub const fn new() -> Self {
        Self { zone_minutes: None }
    }
    pub const fn withTimezoneOffset(minutes_east: i32) -> Self {
        Self {
            zone_minutes: Some(minutes_east),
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
        let mut text = String::new();
        FLOAT_FORMAT
            .format_double(value, &mut text)
            .expect("no digit is needed for this rounding mode");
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
        let offset = Iso8601Date::offsetAt(self.zone_minutes, milliseconds);
        let [year, month, day, _, _, _, _] = date_parts(milliseconds.wrapping_add(offset));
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
        } else if constants.is_empty() {
            Err(format!("{type_name} is not an enum class"))
        } else {
            // Java prints the canonical name of the class.
            let type_name = type_name.replace('$', ".");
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
        let local = midnight(y, m, d);
        Ok(match self.zone_minutes {
            Some(minutes) => local.wrapping_sub(i64::from(minutes) * 60_000),
            None => Iso8601Date::fromLocalTime(local),
        })
    }
    pub fn parseIso8601Date(&self, s: &str) -> Result<Iso8601Date, InvalidDateException> {
        Iso8601Date::new(s).map(|date| match self.zone_minutes {
            Some(minutes) => date.withTimezoneOffset(minutes),
            None => date,
        })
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
    let token = java_trim(s);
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
