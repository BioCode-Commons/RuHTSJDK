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
    util::{FormatUtil, IOUtilError, InvalidDateException, Iso8601Date, StringUtil},
    BinaryTagCodec, SAMFormatException, SAMTagValue as Value, TagValueAndUnsignedArrayFlag,
};
use java_behavior::decimal::float_to_string;
use std::fmt::Display;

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
    /// An unsigned array keeps the behavior of the Java wrapper: `encode` rejects it. Use
    /// `encodeUnsignedArray`, or take the array and its flag with `intoParts`.
    pub fn getValue(&self) -> &Value {
        &self.value.value
    }
    pub fn isUnsignedArray(&self) -> bool {
        self.value.isUnsignedArray
    }
    pub fn intoParts(self) -> (String, TagValueAndUnsignedArrayFlag) {
        (self.key, Self::record_value(self.value))
    }

    /// A record has a flag of its own. Unwrap only this view of an array, and leave
    /// other decoded entries that share its storage.
    fn record_value(mut flagged: TagValueAndUnsignedArrayFlag) -> TagValueAndUnsignedArrayFlag {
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

    pub fn encode(&self, name: &str, value: &Value) -> Result<String, String> {
        self.text(name, value, false)
    }
    fn text(&self, name: &str, value: &Value, unsigned: bool) -> Result<String, String> {
        let mut text = Vec::with_capacity(name.len() + 16);
        self.append(&mut text, name, value, unsigned)?;
        Ok(String::from_utf8(text).expect("text of a tag"))
    }
    /// Append what `encode` returns, or `encodeUnsignedArray` for an unsigned array, in
    /// UTF-8. After an error `text` is as before.
    pub(super) fn append(
        &self,
        text: &mut Vec<u8>,
        name: &str,
        value: &Value,
        unsigned: bool,
    ) -> Result<(), String> {
        let start = text.len();
        text.extend_from_slice(name.as_bytes());
        let result = append_value(text, value, unsigned);
        if result.is_err() {
            text.truncate(start);
        }
        result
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
        self.text(name, array, true)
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

    // Equivalence: EQH-TEXT-FIELDS
    /// A plain integer or text under a valid key, with the code of the key. The regular decoder
    /// takes all others, so that their messages and flags stay what they are.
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

    /// Like `decode`, for a caller that only needs the key until it has set the value.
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
                let cause = format!("Unparseable date: \"{text}\"");
                InvalidDateException::withMessageAndCause(
                    format!("Could not parse as date: {text}"),
                    IOUtilError::new("java.text.ParseException", cause),
                )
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

fn append_value(out: &mut Vec<u8>, value: &Value, unsigned: bool) -> Result<(), String> {
    if unsigned {
        return append_array(out, value, true);
    }
    if value.is_text_unsigned() {
        return Err(
            "When writing BAM, unrecognized tag type htsjdk.samtools.TagValueAndUnsignedArrayFlag"
                .to_owned(),
        );
    }
    if let Some(number) = value.asInteger() {
        BinaryTagCodec::getTagValueType(value).map_err(|e| e.to_string())?;
        out.extend_from_slice(b":i:");
        StringUtil::append_number(out, number);
        return Ok(());
    }
    match value {
        Value::String(s) => {
            out.extend_from_slice(b":Z:");
            out.extend_from_slice(s.as_bytes());
        }
        Value::Character(c) => {
            let c = char::from_u32(u32::from(*c))
                .ok_or("Unpaired UTF-16 code unit in character tag")?;
            out.extend_from_slice(b":A:");
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        Value::Float(n) => {
            let mut digits = String::new();
            float_to_string(*n, &mut digits);
            out.extend_from_slice(b":f:");
            out.extend_from_slice(digits.as_bytes());
        }
        _ => append_array(out, value, false)?,
    }
    Ok(())
}

fn append_array(out: &mut Vec<u8>, value: &Value, unsigned: bool) -> Result<(), String> {
    let mut list = |kind: u8, numbers: &mut dyn Iterator<Item = i64>| {
        out.extend_from_slice(&[b':', b'B', b':', kind]);
        for number in numbers {
            out.push(b',');
            StringUtil::append_number(out, number);
        }
    };
    match value {
        Value::ByteArray(a) if unsigned => {
            a.read(|xs| list(b'C', &mut xs.iter().map(|&x| i64::from(x))));
        }
        Value::ByteArray(a) => a.read(|xs| list(b'c', &mut xs.iter().map(|&x| i64::from(x as i8)))),
        Value::ShortArray(a) if unsigned => {
            a.read(|xs| list(b'S', &mut xs.iter().map(|&x| i64::from(x as u16))));
        }
        Value::ShortArray(a) => a.read(|xs| list(b's', &mut xs.iter().map(|&x| i64::from(x)))),
        Value::IntArray(a) if unsigned => {
            a.read(|xs| list(b'I', &mut xs.iter().map(|&x| i64::from(x as u32))));
        }
        Value::IntArray(a) => a.read(|xs| list(b'i', &mut xs.iter().map(|&x| i64::from(x)))),
        Value::FloatArray(_) if unsigned => {
            return Err("Unrecognized unsigned array type float".to_owned())
        }
        Value::FloatArray(a) => {
            let mut digits = String::from(":B:f");
            a.read(|xs| {
                for &x in xs {
                    digits.push(',');
                    float_to_string(x, &mut digits);
                }
            });
            out.extend_from_slice(digits.as_bytes());
        }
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
