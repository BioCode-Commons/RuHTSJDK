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

//! HTSJDK text utilities. Java character offsets count UTF-16 code units.
//! Byte conversions map the low eight bits of each unit, independent of UTF-8.
#![allow(non_snake_case)]

use java_behavior::math;
use std::fmt::Display;
use std::io::{self, Read};

/// `String.trim`: without the characters up to the space at both ends.
pub(crate) fn java_trim(text: &str) -> &str {
    text.trim_matches(|c| c <= ' ')
}

pub struct StringUtil;

fn whitespace(c: char) -> bool {
    match c {
        '\u{001c}'..='\u{001f}' => true,
        '\u{0085}' | '\u{00a0}' | '\u{2007}' | '\u{202f}' => false,
        _ => c.is_whitespace(),
    }
}

fn checked_range(
    offset: usize,
    length: usize,
    size: usize,
) -> Result<std::ops::Range<usize>, String> {
    match offset.checked_add(length) {
        Some(end) if end <= size => Ok(offset..end),
        _ => Err(format!("offset {offset}, count {length}, length {size}")),
    }
}

impl StringUtil {
    pub const EMPTY_STRING: &'static str = "";
    pub fn join<T: Display>(separator: &str, objects: impl IntoIterator<Item = T>) -> String {
        use std::fmt::Write;
        let mut result = String::new();
        for (i, value) in objects.into_iter().enumerate() {
            if i > 0 {
                result.push_str(separator);
            }
            write!(result, "{value}").unwrap();
        }
        result
    }
    /// Borrow fields into the caller's fixed-size buffer. Leave unused slots untouched.
    pub fn split<'a>(s: &'a str, tokens: &mut [&'a str], delim: char) -> Result<usize, String> {
        Self::fields(s, tokens, delim, false)
    }
    pub fn splitConcatenateExcessTokens<'a>(
        s: &'a str,
        tokens: &mut [&'a str],
        delim: char,
    ) -> Result<usize, String> {
        Self::fields(s, tokens, delim, true)
    }
    fn fields<'a>(
        mut s: &'a str,
        tokens: &mut [&'a str],
        delim: char,
        concat: bool,
    ) -> Result<usize, String> {
        let mut n = 0;
        let mut at = s.find(delim);
        if tokens.is_empty() {
            return if at.is_some() && !concat {
                Ok(0)
            } else {
                Err("Index 0 out of bounds for length 0".into())
            };
        }
        if at.is_none() {
            tokens[0] = s;
            return Ok(1);
        }
        let max = tokens.len() - usize::from(concat);
        while let Some(i) = at {
            if n >= max {
                break;
            }
            tokens[n] = &s[..i];
            n += 1;
            s = &s[i + delim.len_utf8()..];
            at = s.find(delim);
        }
        if n < tokens.len() && !s.is_empty() {
            tokens[n] = s;
            n += 1;
        }
        Ok(n)
    }
    pub const fn toLowerCase(b: u8) -> u8 {
        b.to_ascii_lowercase()
    }
    pub const fn toUpperCase(b: u8) -> u8 {
        b.to_ascii_uppercase()
    }
    pub fn toUpperCaseInPlace(bytes: &mut [u8]) {
        bytes.make_ascii_uppercase();
    }
    pub fn assertCharactersNotInString<'a>(s: &'a str, chars: &[char]) -> Result<&'a str, String> {
        if let Some(c) = s.chars().find(|c| chars.contains(c)) {
            return Err(format!("Supplied String contains illegal character '{c}'."));
        }
        Ok(s)
    }
    /// Use `wordWrapUtf16` to preserve an unpaired surrogate at a line break.
    pub fn wordWrap(s: &str, maxLineLength: usize) -> Result<String, String> {
        if s.len() <= maxLineLength && !s.contains('\n') {
            return Ok(s.into());
        }
        let units: Vec<_> = s.encode_utf16().collect();
        let wrapped = Self::wordWrapUtf16(&units, maxLineLength)?;
        String::from_utf16(&wrapped).map_err(|_| "Line break splits a UTF-16 surrogate pair".into())
    }
    /// Lossless Java wordWrap over UTF-16 code units, including unpaired
    /// surrogates. Java String.split removes trailing empty lines.
    pub fn wordWrapUtf16(units: &[u16], maxLineLength: usize) -> Result<Vec<u16>, String> {
        let mut result = Vec::with_capacity(units.len());
        let end = units.iter().rposition(|&u| u != 10).map_or(0, |i| i + 1);
        for line in units[..end].split(|&u| u == 10) {
            if !result.is_empty() {
                result.push(10);
            }
            Self::append_wrapped_line(line, maxLineLength, &mut result)?;
        }
        if units.last() == Some(&10) {
            result.push(10);
        }
        Ok(result)
    }
    /// Use `wordWrapSingleLineUtf16` when wrapping can split a surrogate pair.
    pub fn wordWrapSingleLine(s: &str, maxLineLength: usize) -> Result<String, String> {
        if s.len() <= maxLineLength {
            return Ok(s.into());
        }
        let units: Vec<_> = s.encode_utf16().collect();
        let wrapped = Self::wordWrapSingleLineUtf16(&units, maxLineLength)?;
        String::from_utf16(&wrapped).map_err(|_| "Line break splits a UTF-16 surrogate pair".into())
    }
    /// Preserve the exact sequence of Java char values around each inserted LF.
    pub fn wordWrapSingleLineUtf16(
        units: &[u16],
        maxLineLength: usize,
    ) -> Result<Vec<u16>, String> {
        let mut out = Vec::with_capacity(units.len());
        Self::append_wrapped_line(units, maxLineLength, &mut out)?;
        Ok(out)
    }
    fn append_wrapped_line(
        units: &[u16],
        maxLineLength: usize,
        out: &mut Vec<u16>,
    ) -> Result<(), String> {
        if units.len() <= maxLineLength {
            out.extend_from_slice(units);
            return Ok(());
        }
        if maxLineLength == 0 {
            return Err("Line length must be positive".into());
        }
        let space = |u: u16| char::from_u32(u.into()).is_some_and(whitespace);
        let mut start = 0usize;
        while start < units.len() {
            let limit = units.len().min(start.saturating_add(maxLineLength));
            let mut end = if limit - start < maxLineLength {
                limit
            } else {
                units[start..limit]
                    .iter()
                    .rposition(|c| space(*c))
                    .map_or(start, |i| start + i)
            };
            while end < units.len() && space(units[end]) {
                end += 1;
            }
            if end == start {
                end = limit;
            }
            if start != 0 {
                out.push(10);
            }
            out.extend_from_slice(&units[start..end]);
            start = end;
        }
        Ok(())
    }
    pub fn intValuesToString<T: Display>(values: &[T]) -> String {
        Self::join(", ", values)
    }
    /// Append `value` in decimal, as `StringBuilder.append(long)` does.
    pub(crate) fn append_number(text: &mut Vec<u8>, value: i64) {
        let mut digits = [0; 20];
        let mut at = digits.len();
        let mut rest = value.unsigned_abs();
        loop {
            at -= 1;
            digits[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        if value < 0 {
            text.push(b'-');
        }
        text.extend_from_slice(&digits[at..]);
    }
    pub fn bytesToString(bytes: &[u8]) -> String {
        if bytes.is_ascii() {
            return std::str::from_utf8(bytes).unwrap().to_owned();
        }
        bytes.iter().copied().map(char::from).collect()
    }
    pub fn bytesToStringRange(
        bytes: &[u8],
        offset: usize,
        length: usize,
    ) -> Result<String, String> {
        Ok(Self::bytesToString(
            &bytes[checked_range(offset, length, bytes.len())?],
        ))
    }
    pub fn stringToBytes(s: &str) -> Vec<u8> {
        if s.is_ascii() {
            return s.as_bytes().to_vec();
        }
        s.encode_utf16().map(|c| c as u8).collect()
    }
    pub fn stringToBytesRange(s: &str, offset: usize, length: usize) -> Result<Vec<u8>, String> {
        if s.is_ascii() {
            return Ok(s.as_bytes()[checked_range(offset, length, s.len())?].to_vec());
        }
        checked_range(offset, length, s.encode_utf16().count())?;
        Ok(s.encode_utf16()
            .skip(offset)
            .take(length)
            .map(|c| c as u8)
            .collect())
    }
    pub fn readNullTerminatedString(reader: &mut (impl Read + ?Sized)) -> io::Result<String> {
        let mut text = String::new();
        let mut byte = [0];
        loop {
            reader.read_exact(&mut byte)?;
            if byte[0] == 0 {
                return Ok(text);
            }
            text.push(char::from(byte[0]));
        }
    }
    /// Copy up to the first invalid index. A Java array assignment evaluates
    /// the source element before checking the destination index.
    pub fn charsToBytes(
        chars: &[u16],
        charOffset: usize,
        length: usize,
        bytes: &mut [u8],
        byteOffset: usize,
    ) -> Result<(), String> {
        let src = chars.len().saturating_sub(charOffset);
        let dst = bytes.len().saturating_sub(byteOffset);
        let count = length.min(src).min(dst);
        if count > 0 {
            let source = &chars[charOffset..charOffset + count];
            let target = &mut bytes[byteOffset..byteOffset + count];
            for (a, b) in source.iter().zip(target) {
                *b = *a as u8;
            }
        }
        if count != length {
            let (index, size) = if src <= dst {
                (charOffset + count, chars.len())
            } else {
                (byteOffset + count, bytes.len())
            };
            return Err(format!("Index {index} out of bounds for length {size}"));
        }
        Ok(())
    }
    /// Java signed offsets and length. Nonpositive lengths perform no array
    /// accesses, including when either offset is out of bounds.
    pub fn charsToBytesSigned(
        chars: &[u16],
        charOffset: i32,
        length: i32,
        bytes: &mut [u8],
        byteOffset: i32,
    ) -> Result<(), String> {
        if length <= 0 {
            return Ok(());
        }
        if charOffset < 0 || charOffset as usize >= chars.len() {
            return Err(format!(
                "Index {charOffset} out of bounds for length {}",
                chars.len()
            ));
        }
        if byteOffset < 0 {
            return Err(format!(
                "Index {byteOffset} out of bounds for length {}",
                bytes.len()
            ));
        }
        Self::charsToBytes(
            chars,
            charOffset as usize,
            length as usize,
            bytes,
            byteOffset as usize,
        )
    }
    pub const fn charToByte(unit: u16) -> u8 {
        unit as u8
    }
    pub const fn byteToChar(b: u8) -> char {
        b as char
    }
    pub fn bytesToHexString(data: &[u8]) -> String {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        let mut text = String::with_capacity(data.len() * 2);
        for &b in data {
            text.push(DIGITS[usize::from(b >> 4)] as char);
            text.push(DIGITS[usize::from(b & 15)] as char);
        }
        text
    }
    pub fn hexStringToBytes(s: &str) -> Result<Vec<u8>, String> {
        let length = s.encode_utf16().count();
        if !length.is_multiple_of(2) {
            return Err(format!(
                "Hex representation of byte string does not have even number of hex chars: {s}"
            ));
        }
        let mut chars = s.chars();
        let mut bytes = Vec::with_capacity(length / 2);
        while let Some(high) = chars.next() {
            let h = Self::fromHexDigit(high)?;
            let l = Self::fromHexDigit(
                chars
                    .next()
                    .ok_or_else(|| format!("Not a valid hex digit: {high}"))?,
            )?;
            bytes.push((h << 4) | l);
        }
        Ok(bytes)
    }
    pub fn toHexDigit(value: i32) -> u16 {
        value.wrapping_add(if value < 10 { 48 } else { 55 }) as u16
    }
    pub fn fromHexDigit(c: char) -> Result<u8, String> {
        if let Some(d) = c.to_digit(16) {
            return Ok(d as u8);
        }
        // Character.digit(char, 16) accepts full-width A-F and decimal digits
        // from every Basic Multilingual Plane decimal digit set.
        match c {
            'Ａ'..='Ｆ' => return Ok(10 + (c as u32 - 0xff21) as u8),
            'ａ'..='ｆ' => return Ok(10 + (c as u32 - 0xff41) as u8),
            _ => {}
        }
        const ZEROS: &[u32] = &[
            0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66,
            0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80,
            0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50,
            0xabf0, 0xff10,
        ];
        for &zero in ZEROS {
            let n = (c as u32).wrapping_sub(zero);
            if n < 10 {
                return Ok(n as u8);
            }
        }
        Err(format!("Not a valid hex digit: {c}"))
    }
    pub fn reverseString(s: &str) -> String {
        s.chars().rev().collect()
    }
    pub fn isBlank(s: Option<&str>) -> bool {
        s.is_none_or(|text| text.chars().all(whitespace))
    }
    pub fn repeatCharNTimes(c: char, repeatNumber: usize) -> String {
        c.to_string().repeat(repeatNumber)
    }
    pub fn asEmptyIfNull<T: Display>(s: Option<T>) -> String {
        s.map(|v| v.to_string()).unwrap_or_default()
    }

    /// Match HTSJDK's rolling rows, including the zero at the end of the
    /// initial row. The upstream UTF-8 loop indexes a UTF-16-sized array.
    pub fn levenshteinDistance(
        s1: &str,
        s2: &str,
        swap: i32,
        substitution: i32,
        insertion: i32,
        deletion: i32,
    ) -> Result<i32, String> {
        let (a, b) = (s1.as_bytes(), s2.as_bytes());
        if !s2.is_ascii() {
            let width = s2.encode_utf16().count() + 1;
            return Err(format!("Index {width} out of bounds for length {width}"));
        }
        let mut prev2 = vec![0i32; b.len() + 1];
        let mut prev = prev2.clone();
        let mut current = prev2.clone();
        for (j, v) in prev[..b.len()].iter_mut().enumerate() {
            *v = (j as i32).wrapping_mul(insertion);
        }
        for (i, &x) in a.iter().enumerate() {
            current[0] = ((i + 1) as i32).wrapping_mul(deletion);
            for (j, &y) in b.iter().enumerate() {
                let mut cost = prev[j].wrapping_add(if x == y { 0 } else { substitution });
                if i != 0 && j != 0 && a[i - 1] == y && b[j - 1] == x {
                    cost = cost.min(prev2[j - 1].wrapping_add(swap));
                }
                current[j + 1] = cost
                    .min(prev[j + 1].wrapping_add(deletion))
                    .min(current[j].wrapping_add(insertion));
            }
            std::mem::swap(&mut prev2, &mut prev);
            std::mem::swap(&mut prev, &mut current);
        }
        Ok(prev[b.len()])
    }
    pub fn hammingDistance(s1: &str, s2: &str) -> Result<i32, String> {
        let a = s1.encode_utf16().count();
        let b = s2.encode_utf16().count();
        if a != b {
            return Err(format!("Attempted to determine Hamming distance of strings with differing lengths. The first string has length {a} and the second string has length {b}."));
        }
        Ok(s1
            .encode_utf16()
            .zip(s2.encode_utf16())
            .filter(|(x, y)| x != y)
            .count() as i32)
    }
    pub fn isWithinHammingDistance(s1: &str, s2: &str, max: i32) -> Result<bool, String> {
        if s1.encode_utf16().count() != s2.encode_utf16().count() {
            return Err("Attempted to determine if two strings of different length were within a specified edit distance.".into());
        }
        let mut dist = 0;
        for (x, y) in s1.encode_utf16().zip(s2.encode_utf16()) {
            if x != y {
                dist += 1;
                if dist > max {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
    /// English units with the half-up decimal rounding used by Java Formatter.
    pub fn humanReadableByteCount(bytes: i64) -> String {
        if bytes < 1024 {
            return format!("{bytes} B");
        }
        let exponent = (math::log(bytes as f64) / math::log(1024.0)) as i32;
        let suffix = b"kMGTPE"[exponent as usize - 1] as char;
        let value = bytes as f64 / math::pow(1024.0, f64::from(exponent));
        // Multiplying by ten can round a value just below a decimal midpoint
        // onto that midpoint. Compare the original value with the nearest
        // f64 for the exact decimal threshold (2n + 1) / 20 instead.
        let lower = (value * 10.0) as i64;
        let midpoint = (2 * lower + 1) as f64 / 20.0;
        let tenths = lower + i64::from(value >= midpoint);
        format!("{}.{} {suffix}B", tenths / 10, tenths % 10)
    }
}
