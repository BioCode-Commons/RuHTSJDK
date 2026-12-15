/*
 * The MIT License
 *
 * Copyright (c) 2016 Nils Homer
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

//! SAM flag field inference, parsing and rendering.
#![allow(non_snake_case)]

use super::{
    util::{FormatUtil, StringUtil},
    SAMFlag, SAMFormatException,
};
use std::{borrow::Cow, fmt};

#[derive(Debug)]
pub enum SamFlagFieldError {
    Format(SAMFormatException),
    NumberFormat(String),
}
impl SamFlagFieldError {
    fn format(message: impl Into<String>) -> Self {
        Self::Format(SAMFormatException::withMessage(message))
    }
    pub fn className(&self) -> &'static str {
        match self {
            Self::Format(e) => e.getClassName(),
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::Format(e) => e.getMessage().unwrap_or(""),
            Self::NumberFormat(s) => s,
        }
    }
}
impl fmt::Display for SamFlagFieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for SamFlagFieldError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SamFlagField {
    NONE,
    DECIMAL,
    HEXADECIMAL,
    OCTAL,
    STRING,
}

type FlagResult<T> = Result<T, SamFlagFieldError>;

impl SamFlagField {
    pub const fn values() -> &'static [Self] {
        &[
            Self::NONE,
            Self::DECIMAL,
            Self::HEXADECIMAL,
            Self::OCTAL,
            Self::STRING,
        ]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::NONE => "NONE",
            Self::DECIMAL => "DECIMAL",
            Self::HEXADECIMAL => "HEXADECIMAL",
            Self::OCTAL => "OCTAL",
            Self::STRING => "STRING",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|v| v.name() == name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.SamFlagField.{name}"))
    }

    pub fn format(self, flag: i32) -> FlagResult<String> {
        use SAMFlag::*;
        match self {
            Self::NONE => Err(SamFlagFieldError::format(
                "NONE not allowed for the SamFlagField when writing the SAM flag field.",
            )),
            Self::DECIMAL => Ok(flag.to_string()),
            Self::HEXADECIMAL => Ok(format!("{flag:#x}")),
            Self::OCTAL => Ok(format!("0{flag:o}")),
            Self::STRING => {
                let mut result = String::with_capacity(12);
                let paired = READ_PAIRED.isSet(flag);
                let unmapped = READ_UNMAPPED.isSet(flag);
                result.push(if unmapped { 'u' } else { 'm' });
                if READ_REVERSE_STRAND.isSet(flag) {
                    result.push('r');
                } else if !unmapped {
                    result.push('f');
                }
                if MATE_UNMAPPED.isSet(flag) {
                    result.push('U');
                } else if paired {
                    result.push('M');
                }
                if MATE_REVERSE_STRAND.isSet(flag) {
                    result.push('R');
                } else if paired {
                    result.push('F');
                }
                for (bit, symbol) in [
                    (READ_PAIRED, 'p'),
                    (PROPER_PAIR, 'P'),
                    (FIRST_OF_PAIR, '1'),
                    (SECOND_OF_PAIR, '2'),
                    (SECONDARY_ALIGNMENT, 's'),
                    (SUPPLEMENTARY_ALIGNMENT, 'S'),
                    (READ_FAILS_VENDOR_QUALITY_CHECK, 'x'),
                    (DUPLICATE_READ, 'd'),
                ] {
                    if bit.isSet(flag) {
                        result.push(symbol);
                    }
                }
                Ok(result)
            }
        }
    }

    /// Infer a field type by prefix only. A leading zero followed by
    /// another character selects octal unless the prefix is 0x or 0X.
    pub fn of(flag: &str) -> FlagResult<Self> {
        let Some(first) = flag.chars().next() else {
            return Err(SamFlagFieldError::format(
                "Could not determine flag field type; saw an empty flag field",
            ));
        };
        Ok(if flag.starts_with("0x") || flag.starts_with("0X") {
            Self::HEXADECIMAL
        } else if first == '0' && flag.len() > 1 {
            Self::OCTAL
        } else if first.is_ascii_digit()
            || (!first.is_ascii() && StringUtil::fromHexDigit(first).is_ok_and(|n| n < 10))
        {
            Self::DECIMAL
        } else {
            Self::STRING
        })
    }

    /// Parse only after checking that the inferred type matches this field.
    pub fn parse(self, flag: &str) -> FlagResult<i32> {
        let actual = Self::of(flag)?;
        if self != actual {
            return Err(SamFlagFieldError::format(format!(
                "{self} sam flag must start with [1-9] but found '{flag}' ({actual})"
            )));
        }
        self.parse_inferred(flag)
    }
    pub fn parseDefault(flag: &str) -> FlagResult<i32> {
        Self::of(flag)?.parse_inferred(flag)
    }

    fn parse_inferred(self, flag: &str) -> FlagResult<i32> {
        use SAMFlag::*;
        match self {
            Self::NONE => Err(SamFlagFieldError::format(
                "NONE not allowed for the SamFlagField when reading the SAM flag field.",
            )),
            Self::DECIMAL => FormatUtil::new()
                .parseInt(flag)
                .map_err(SamFlagFieldError::NumberFormat),
            Self::HEXADECIMAL => parse_radix(&flag[2..], 16),
            Self::OCTAL => parse_radix(flag, 8),
            Self::STRING => {
                let mut result = 0;
                for ch in flag.chars() {
                    let bit = match ch {
                        'p' => READ_PAIRED,
                        'P' => PROPER_PAIR,
                        'u' => READ_UNMAPPED,
                        'U' => MATE_UNMAPPED,
                        'r' => READ_REVERSE_STRAND,
                        'R' => MATE_REVERSE_STRAND,
                        '1' => FIRST_OF_PAIR,
                        '2' => SECOND_OF_PAIR,
                        's' => SECONDARY_ALIGNMENT,
                        'x' => READ_FAILS_VENDOR_QUALITY_CHECK,
                        'd' => DUPLICATE_READ,
                        'S' => SUPPLEMENTARY_ALIGNMENT,
                        'f' | 'F' | 'm' | 'M' | '_' => continue,
                        _ => {
                            // Java prints one UTF-16 code unit for the rejected character.
                            let unit = if ch.len_utf16() > 1 { '?' } else { ch };
                            return Err(SamFlagFieldError::format(format!(
                                "Unknown flag character '{unit}' in flag '{flag}'"
                            )));
                        }
                    };
                    result |= bit.intValue();
                }
                Ok(result)
            }
        }
    }
}

fn parse_radix(input: &str, radix: u32) -> FlagResult<i32> {
    let normalized = if input.is_ascii() {
        Cow::Borrowed(input)
    } else {
        Cow::Owned(
            input
                .chars()
                .map(|c| {
                    StringUtil::fromHexDigit(c)
                        .ok()
                        .and_then(|n| char::from_digit(u32::from(n), 16))
                        .unwrap_or(c)
                })
                .collect::<String>(),
        )
    };
    i32::from_str_radix(&normalized, radix).map_err(|_| {
        SamFlagFieldError::NumberFormat(format!(
            "For input string: \"{input}\" under radix {radix}"
        ))
    })
}

impl fmt::Display for SamFlagField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
