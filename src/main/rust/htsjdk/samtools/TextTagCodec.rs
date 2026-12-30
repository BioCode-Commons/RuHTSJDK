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

//! Typed SAM text fields, including the legacy H input representation.
//!
//! An unsigned array uses the same fixed-width storage as a signed one.
//! The separate flag controls widening when the tag is emitted as text.
#![allow(non_snake_case)]

use super::{
    util::{FormatUtil, InvalidDateException, Iso8601Date, StringUtil},
    BinaryTagCodec, SAMFormatException, SAMTagValue as Value, TagValueAndUnsignedArrayFlag,
};
use std::fmt::{Display, Write};

/// Immutable key and value returned by decode. The flag is explicit even
/// for scalar types so a caller can pass this directly to a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTag {
    key: String,
    value: TagValueAndUnsignedArrayFlag,
}
impl DecodedTag {
    pub fn getKey(&self) -> &str {
        &self.key
    }
    /// An unsigned array retains the Java wrapper behavior for encode().
    /// Use encodeUnsignedArray() or transfer the separate flag via intoParts().
    pub fn getValue(&self) -> &Value {
        &self.value.value
    }
    pub fn isUnsignedArray(&self) -> bool {
        self.value.isUnsignedArray
    }
    pub fn intoParts(self) -> (String, TagValueAndUnsignedArrayFlag) {
        (self.key, Self::record_value(self.value))
    }

    fn record_value(mut flagged: TagValueAndUnsignedArrayFlag) -> TagValueAndUnsignedArrayFlag {
        // A SAMRecord carries its own flag. Unwrap only this array view,
        // leaving other decoded entries sharing the storage untouched.
        if flagged.isUnsignedArray {
            flagged.value.set_text_unsigned(false);
        }
        flagged
    }
    pub fn setValue(&mut self, _value: Value) -> Result<(), super::util::IteratorError> {
        Err(super::util::IteratorError::UnsupportedOperationException(
            None,
        ))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TextTagCodec;
impl TextTagCodec {
    pub const fn new() -> Self {
        Self
    }

    // SAM numeric columns and scalar tags are signed decimal. Emit pairs
    // directly for the frequent small values and use bounded stack space
    // for larger fields, including unsigned BAM integers widened to i64.
    pub(super) fn append_decimal(text: &mut String, value: i64) {
        const PAIRS: [[u8; 2]; 100] = {
            let mut pairs = [[0; 2]; 100];
            let mut i = 0;
            while i < 100 {
                pairs[i] = [b'0' + (i / 10) as u8, b'0' + (i % 10) as u8];
                i += 1;
            }
            pairs
        };
        let mut n = value.unsigned_abs();
        if value < 0 {
            text.push('-');
        }
        if n < 10 {
            text.push(char::from(b'0' + n as u8));
            return;
        }
        if n < 100 {
            let [hi, lo] = PAIRS[n as usize];
            text.push(char::from(hi));
            text.push(char::from(lo));
            return;
        }
        let mut bytes = [0u8; 20];
        let mut pos = bytes.len();
        while n >= 100 {
            pos -= 2;
            bytes[pos..pos + 2].copy_from_slice(&PAIRS[(n % 100) as usize]);
            n /= 100;
        }
        pos -= 2;
        bytes[pos..pos + 2].copy_from_slice(&PAIRS[n as usize]);
        pos += usize::from(n < 10);
        text.push_str(std::str::from_utf8(&bytes[pos..]).expect("decimal ASCII"));
    }

    pub fn encode(&self, name: &str, value: &Value) -> Result<String, String> {
        let mut text = String::with_capacity(name.len() + 16);
        self.encode_into(&mut text, name, value, false)?;
        Ok(text)
    }

    /// Append directly to a SAM line and preserve the ordinary codec's
    /// validation and numeric formatting. Discard the line on error.
    pub(super) fn encode_into(
        &self,
        text: &mut String,
        name: &str,
        value: &Value,
        unsigned: bool,
    ) -> Result<(), String> {
        if unsigned {
            text.push_str(name);
            return append_array(text, value, true);
        }
        if value.is_text_unsigned() {
            return Err("When writing BAM, unrecognized tag type htsjdk.samtools.TagValueAndUnsignedArrayFlag".to_owned());
        }
        text.push_str(name);
        if let Some(number) = value.asInteger() {
            BinaryTagCodec::getTagValueType(value).map_err(|e| e.to_string())?;
            text.push_str(":i:");
            Self::append_decimal(text, number);
            return Ok(());
        }
        match value {
            Value::String(s) => {
                text.push_str(":Z:");
                text.push_str(s);
            }
            Value::Character(c) => {
                text.push_str(":A:");
                text.push(
                    char::from_u32(u32::from(*c))
                        .ok_or("Unpaired UTF-16 code unit in character tag")?,
                );
            }
            Value::Float(n) => {
                text.push_str(":f:");
                format_float(*n, text);
            }
            _ => append_array(text, value, false)?,
        }
        Ok(())
    }
    /// Preserve a single Java surrogate code unit in a character tag.
    pub fn encodeUtf16(&self, name: &str, value: &Value) -> Result<Vec<u16>, String> {
        if let Value::Character(c) = value {
            let mut text: Vec<_> = name.encode_utf16().collect();
            text.extend([':' as u16, 'A' as u16, ':' as u16, *c]);
            return Ok(text);
        }
        Ok(self.encode(name, value)?.encode_utf16().collect())
    }
    pub fn encodeUnsignedArray(&self, name: &str, array: &Value) -> Result<String, String> {
        let mut text = String::with_capacity(name.len() + 16);
        self.encode_into(&mut text, name, array, true)?;
        Ok(text)
    }
    pub fn encodeUntypedTag(&self, name: &str, value: impl Display) -> String {
        format!("{name}:{value}")
    }

    pub fn decode(&self, text: &str) -> Result<DecodedTag, SAMFormatException> {
        let (key, value) = self.decode_parts(text)?;
        Ok(DecodedTag {
            key: key.to_owned(),
            value,
        })
    }

    // A canonical key is already two ASCII bytes in SAM binary order.
    // Use the regular decoder for wide integers, non-ASCII digits, arrays,
    // and all other cases so their exact diagnostics and flags are kept.
    pub(super) fn simple_record_tag(&self, text: &str) -> Option<(i16, Value)> {
        let &[lo, hi, b':', kind, b':', ..] = text.as_bytes() else {
            return None;
        };
        if !lo.is_ascii_alphabetic() || !hi.is_ascii_alphanumeric() {
            return None;
        }
        let value = match kind {
            b'i' => Value::Integer(text[5..].parse().ok()?),
            b'Z' => Value::String(text[5..].to_owned()),
            _ => return None,
        };
        Some((i16::from_le_bytes([lo, hi]), value))
    }

    // The parser immediately packs a key and stores only its numeric code.
    // Borrow the current field until the original setter finishes.
    pub(super) fn decode_for_record<'a>(
        &self,
        text: &'a str,
    ) -> Result<(&'a str, TagValueAndUnsignedArrayFlag), SAMFormatException> {
        let (key, value) = self.decode_parts(text)?;
        Ok((key, DecodedTag::record_value(value)))
    }

    fn decode_parts<'a>(
        &self,
        text: &'a str,
    ) -> Result<(&'a str, TagValueAndUnsignedArrayFlag), SAMFormatException> {
        let mut fields = [""; 3];
        let n = StringUtil::splitConcatenateExcessTokens(text, &mut fields, ':')
            .map_err(SAMFormatException::withMessage)?;
        if n < 2 {
            return Err(SAMFormatException::withMessage(format!(
                "Not enough fields in tag '{text}'"
            )));
        }
        let [key, kind, s] = fields;
        let value = if kind == "B" {
            array(s)?
        } else {
            let value = match kind {
                "Z" => Value::String(s.to_owned()),
                "A" => {
                    let mut chars = s.encode_utf16();
                    match (chars.next(), chars.next()) {
                        (Some(c), None) => Value::Character(c),
                        _ => {
                            return Err(SAMFormatException::withMessage(
                                "Tag of type A should have a single-character value",
                            ))
                        }
                    }
                }
                "i" => {
                    let n = FormatUtil::new().parseLong(s).map_err(|_| {
                        SAMFormatException::withMessage(
                            "Tag of type i should have signed decimal value",
                        )
                    })?;
                    if let Ok(n) = i32::try_from(n) {
                        Value::Integer(n)
                    } else if u32::try_from(n).is_ok() {
                        Value::Long(n)
                    } else {
                        return Err(SAMFormatException::withMessage(format!("Integer is out of range for both a 32-bit signed and unsigned integer: {s}")));
                    }
                }
                "f" => Value::Float(parse_float(s).ok_or_else(|| {
                    SAMFormatException::withMessage(
                        "Tag of type f should have single-precision floating point value",
                    )
                })?),
                "H" => StringUtil::hexStringToBytes(s)
                    .map_err(|_| {
                        SAMFormatException::withMessage(
                            "Tag of type H should have valid hex string with even number of digits",
                        )
                    })?
                    .into(),
                _ => {
                    return Err(SAMFormatException::withMessage(format!(
                        "Unrecognized tag type: {kind}"
                    )))
                }
            };
            TagValueAndUnsignedArrayFlag::signed(value)
        };
        Ok((key, value))
    }

    /// Parse ISO-8601 first, then common English date/time forms in UTC.
    /// The legacy JVM Date parser's locale-specific grammar is not portable.
    pub fn decodeDate(&self, text: &str) -> Result<Iso8601Date, InvalidDateException> {
        Iso8601Date::new(text).or_else(|_| {
            legacy_date(text).ok_or_else(|| {
                InvalidDateException::withMessage(format!("Could not parse as date: {text}"))
            })
        })
    }
}

fn parse_float(text: &str) -> Option<f32> {
    if matches!(text, "?" | "-?") {
        return None;
    }
    FormatUtil::new().parseFloat(text).ok()
}

// Match the decimal spelling used by Java 17 for both scalar and B:f tags.
// Rust's shortest decimal can differ even when it parses to the same bits.
pub(super) fn format_float(n: f32, out: &mut String) {
    if n.is_nan() {
        out.push_str("NaN");
        return;
    }
    if n.is_sign_negative() {
        out.push('-');
    }
    let n = n.abs();
    if n.is_infinite() {
        out.push_str("Infinity");
        return;
    }
    if n == 0.0 {
        out.push_str("0.0");
        return;
    }
    let (mut digits, mut place) = float_decimal(n);
    while digits % 10 == 0 {
        digits /= 10;
        place += 1;
    }
    let start = out.len();
    TextTagCodec::append_decimal(out, digits as i64);
    let len = out.len() - start;
    let split = len as i32 + place;
    if !(-2..=7).contains(&split) {
        if len == 1 {
            out.push_str(".0");
        } else {
            out.insert(start + 1, '.');
        }
        out.push('E');
        TextTagCodec::append_decimal(out, i64::from(split - 1));
    } else if split <= 0 {
        out.insert_str(start, &"0.00"[..(2 - split) as usize]);
    } else if place >= 0 {
        out.extend(std::iter::repeat_n('0', place as usize));
        out.push_str(".0");
    } else {
        out.insert(start + split as usize, '.');
    }
}

// Return (digits, place) for digits * 10^place. Keep all rounding decisions
// in integers, including the half-spacing below exact powers of two.
fn float_decimal(x: f32) -> (u64, i32) {
    let bits = x.to_bits();
    let biased = bits >> 23;
    let mantissa = (bits & 0x7f_ffff) | (u32::from(biased != 0) << 23);
    let precision = mantissa.ilog2() as i32 + 1;
    let exponent = biased.max(1) as i32 - 127 + precision - 24;
    if exponent <= 62 && x.fract() == 0.0 {
        // Java converts exact integers fitting in a signed long by discarding
        // whole decimal places smaller than a quarter of the binary spacing.
        let place = (1_u64 << (exponent - 25).max(0)).ilog10();
        let unit = 10_u64.pow(place);
        return ((x as u64 + unit / 2) / unit, place as i32);
    }

    // Use the same leading-place estimate as FormatUtil::large_decimal. This
    // determines which signed arithmetic path the reference uses.
    let normalized = f64::from(mantissa) / ((1_u32 << (precision - 1)) as f64);
    let mut place = ((normalized - 1.5) * 0.289529654
        + 0.176091259
        + f64::from(exponent) * std::f64::consts::LOG10_2)
        .floor() as i32;
    let extra = i32::from(mantissa.is_power_of_two());
    let shift = exponent - precision - extra - place;
    // In binary32, place lies in [-45, 38]. The largest divisor here is
    // below 2^115, leaving room for the decimal steps without big integers.
    let mut margin = 5_u128.pow((-place).max(0) as u32) << shift.max(0);
    let divisor = 5_u128.pow(place.max(0) as u32) << (-shift).max(0);
    let mut rem = (u128::from(mantissa) << (1 + extra)) * margin;
    // The reference compares ten times the remainder plus margin using
    // signed arithmetic for its small and medium divisors. Test the bounds
    // before multiplying so a wrapped comparison does not require overflow.
    let limit = if divisor <= i32::MAX as u128 / 10 {
        i32::MAX as u128 / 10
    } else {
        i64::MAX as u128 / 10
    };
    let mut digits = 0_u64;
    let first = place;
    loop {
        digits = digits * 10 + (rem / divisor) as u64;
        rem %= divisor;
        let lower = rem < margin;
        let upper = if divisor <= limit {
            margin > limit || (rem + margin <= limit && divisor - rem < margin)
        } else {
            divisor - rem <= margin
        };
        // Scientific notation requires a second digit before rounding.
        if (lower || upper) && (place != first || (-3..=7).contains(&place)) {
            if upper && (!lower || 2 * rem > divisor || (2 * rem == divisor && digits % 2 == 1)) {
                digits += 1;
            }
            return (digits, place);
        }
        place -= 1;
        rem *= 10;
        margin *= 10;
    }
}
fn append_array(out: &mut String, value: &Value, unsigned: bool) -> Result<(), String> {
    out.push_str(":B:");
    match value {
        Value::ByteArray(a) => a.read(|xs| {
            out.push(if unsigned { 'C' } else { 'c' });
            for &x in xs {
                let n = if unsigned {
                    i32::from(x)
                } else {
                    i32::from(x as i8)
                };
                let _ = write!(out, ",{n}");
            }
        }),
        Value::ShortArray(a) => a.read(|xs| {
            out.push(if unsigned { 'S' } else { 's' });
            for &x in xs {
                let n = if unsigned {
                    i32::from(x as u16)
                } else {
                    i32::from(x)
                };
                let _ = write!(out, ",{n}");
            }
        }),
        Value::IntArray(a) => a.read(|xs| {
            out.push(if unsigned { 'I' } else { 'i' });
            for &x in xs {
                let n = if unsigned {
                    i64::from(x as u32)
                } else {
                    i64::from(x)
                };
                let _ = write!(out, ",{n}");
            }
        }),
        Value::FloatArray(_) if unsigned => {
            return Err("Unrecognized unsigned array type float".to_owned())
        }
        Value::FloatArray(a) => a.read(|xs| {
            out.push('f');
            for &x in xs {
                out.push(',');
                format_float(x, out);
            }
        }),
        _ => {
            return Err(format!(
                "Non-array passed to encodeUnsignedArray: class {}",
                value.className()
            ))
        }
    }
    Ok(())
}

fn array(text: &str) -> Result<TagValueAndUnsignedArrayFlag, SAMFormatException> {
    let (element, values) = text.split_once(',').unwrap_or((text, ""));
    if element.encode_utf16().count() != 1 {
        return Err(SAMFormatException::withMessage(format!(
            "Unrecognized element type for array tag value: {element}"
        )));
    }
    let values = values.trim_end_matches(',');
    let fields = values.split(',').filter(|_| !values.is_empty());
    if element == "f" {
        let floats = fields
            .map(|s| {
                parse_float(s).ok_or_else(|| {
                    SAMFormatException::withMessage(
                        "Array tag of type f should have single-precision floating point value",
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(TagValueAndUnsignedArrayFlag::signed(floats.into()));
    }
    let (lower, upper, unsigned) = match element {
        "c" => (-128, 127, false),
        "C" => (0, 255, true),
        "s" => (-32768, 32767, false),
        "S" => (0, 65535, true),
        "i" => (i64::from(i32::MIN), i64::from(i32::MAX), false),
        "I" | "İ" => (0, i64::from(u32::MAX), true),
        _ => {
            return Err(SAMFormatException::withMessage(format!(
                "Unrecognized array tag element type: {element}"
            )))
        }
    };
    let parse = FormatUtil::new();
    let nums = fields.map(|s| {
        let n = parse.parseLong(s).map_err(|_| {
            SAMFormatException::withMessage(format!(
                "Array tag of type {element} should have integral value"
            ))
        })?;
        if !(lower..=upper).contains(&n) {
            return Err(SAMFormatException::withMessage(format!(
                "Value for element of array tag of type {element} is out of allowed range: {n}"
            )));
        }
        Ok(n)
    });
    let mut value = match element {
        "c" | "C" => Value::from(
            nums.map(|n| n.map(|n| n as u8))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        "s" | "S" => Value::from(
            nums.map(|n| n.map(|n| n as i16))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        _ => Value::from(
            nums.map(|n| n.map(|n| n as i32))
                .collect::<Result<Vec<_>, _>>()?,
        ),
    };
    if unsigned {
        value.set_text_unsigned(true);
    }
    Ok(TagValueAndUnsignedArrayFlag::new(value, unsigned))
}

fn legacy_date(input: &str) -> Option<Iso8601Date> {
    let mut month = None;
    let mut numbers = Vec::new();
    let mut time = [0u32; 3];
    let mut meridiem = None;
    let mut zone = "Z";
    for token in input
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '/')
        .filter(|s| !s.is_empty())
    {
        if token.starts_with(['+', '-'])
            && token.len() == 5
            && token[1..].bytes().all(|c| c.is_ascii_digit())
        {
            zone = token;
            continue;
        }
        if token.contains(':') {
            let mut fields = token.split(':');
            time[0] = fields.next()?.parse().ok()?;
            time[1] = fields.next()?.parse().ok()?;
            time[2] = fields.next().unwrap_or("0").parse().ok()?;
            if fields.next().is_some() {
                return None;
            }
            continue;
        }
        if let Ok(n) = token.parse::<u32>() {
            numbers.push(n);
            continue;
        }
        let word = token.to_ascii_lowercase();
        match word.as_str() {
            "utc" | "gmt" | "ut" => zone = "Z",
            "est" | "cdt" => zone = "-0500",
            "edt" => zone = "-0400",
            "cst" | "mdt" => zone = "-0600",
            "mst" | "pdt" => zone = "-0700",
            "pst" => zone = "-0800",
            "am" | "pm" => meridiem = Some(word == "pm"),
            _ => {
                let prefix = word.get(..3)?;
                if matches!(
                    prefix,
                    "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun"
                ) {
                    continue;
                }
                month = Some(
                    [
                        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct",
                        "nov", "dec",
                    ]
                    .iter()
                    .position(|&m| m == prefix)? as u32
                        + 1,
                );
            }
        }
    }
    let (year, month, day) = match (month, numbers.as_slice()) {
        (Some(m), [day, year]) => (*year, m, *day),
        (None, [year, m, d]) if *year >= 100 => (*year, *m, *d),
        (None, [m, d, year]) => (*year, *m, *d),
        _ => return None,
    };
    if !(100..=9999).contains(&year) {
        return None;
    }
    if let Some(pm) = meridiem {
        time[0] = time[0] % 12 + if pm { 12 } else { 0 };
    }
    let [h, m, s] = time;
    Iso8601Date::new(&format!("{year}-{month}-{day}T{h}:{m}:{s}{zone}")).ok()
}
