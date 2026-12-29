// DateParser.java
// $Id: DateParser.java,v 1.3 2001/01/04 13:26:19 bmahe Exp $
// (c) COPYRIGHT MIT, INRIA and Keio, 2000.

/*
W3C IPR SOFTWARE NOTICE

Copyright 1995-1998 World Wide Web Consortium, (Massachusetts Institute of
Technology, Institut National de Recherche en Informatique et en
Automatique, Keio University). All Rights Reserved.
http://www.w3.org/Consortium/Legal/

This W3C work (including software, documents, or other related items) is
being provided by the copyright holders under the following license. By
obtaining, using and/or copying this work, you (the licensee) agree that you
have read, understood, and will comply with the following terms and
conditions:

Permission to use, copy, and modify this software and its documentation,
with or without modification,  for any purpose and without fee or royalty is
hereby granted, provided that you include the following on ALL copies of the
software and documentation or portions thereof, including modifications,
that you make:

  1. The full text of this NOTICE in a location viewable to users of the
     redistributed or derivative work.
  2. Any pre-existing intellectual property disclaimers, notices, or terms
     and conditions. If none exist, a short notice of the following form
     (hypertext is preferred, text is permitted) should be used within the
     body of any redistributed or derivative code: "Copyright World Wide
     Web Consortium, (Massachusetts Institute of Technology, Institut
     National de Recherche en Informatique et en Automatique, Keio
     University). All Rights Reserved. http://www.w3.org/Consortium/Legal/"
  3. Notice of any changes or modifications to the W3C files, including the
     date changes were made. (We recommend you provide URIs to the location
     from which the code is derived).

In addition, creators of derivitive works must include the full text of this
NOTICE in a location viewable to users of the derivitive work.

THIS SOFTWARE AND DOCUMENTATION IS PROVIDED "AS IS," AND COPYRIGHT HOLDERS
MAKE NO REPRESENTATIONS OR WARRANTIES, EXPRESS OR IMPLIED, INCLUDING BUT NOT
LIMITED TO, WARRANTIES OF MERCHANTABILITY OR FITNESS FOR ANY PARTICULAR
PURPOSE OR THAT THE USE OF THE SOFTWARE OR DOCUMENTATION WILL NOT INFRINGE
ANY THIRD PARTY PATENTS, COPYRIGHTS, TRADEMARKS OR OTHER RIGHTS.

COPYRIGHT HOLDERS WILL NOT BE LIABLE FOR ANY DIRECT, INDIRECT, SPECIAL OR
CONSEQUENTIAL DAMAGES ARISING OUT OF ANY USE OF THE SOFTWARE OR
DOCUMENTATION.

The name and trademarks of copyright holders may NOT be used in advertising
or publicity pertaining to the software without specific, written prior
permission. Title to copyright in this software and any associated
documentation will at all times remain with copyright holders.

____________________________________

This formulation of W3C's notice and license became active on August 14
1998. See the older formulation for the policy prior to this date. Please
see our Copyright FAQ for common questions about using materials from our
site, including specific terms and conditions for packages like libwww,
Amaya, and Jigsaw. Other questions about this notice can be directed to
site-policy@w3.org .




webmaster
(last updated 14-Aug-1998)

 */

// Modified 2026-12-29 to keep fixed-offset calendar fields in range at signed epoch limits.
// Modified 2026-12-29 to align cutover arithmetic and fractional seconds.
// Modified 2026-12-15 for RuHTSJDK. The Java implementation was adapted to
// Rust with UTC epoch milliseconds and native GregorianCalendar arithmetic.
// Source: https://github.com/samtools/htsjdk/blob/5.0.0/src/main/java/htsjdk/samtools/util/DateParser.java
// The HTSJDK adaptation accepts numeric time zones with or without a colon
// and corrects the direction of the zone adjustment.

#![allow(non_snake_case)]
use super::FormatUtil;
use crate::htsjdk::samtools::SAMException;
use std::{error::Error, fmt};

#[derive(Debug, Default)]
pub struct InvalidDateException(SAMException);

impl InvalidDateException {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn withMessage(message: impl Into<String>) -> Self {
        Self(SAMException::withMessage(message))
    }
    pub fn withCause(cause: impl Error + Send + Sync + 'static) -> Self {
        if let Some(inner) = (&cause as &dyn Error).downcast_ref::<Self>() {
            return Self::withMessageAndCause(inner.toString(), cause);
        }
        Self(SAMException::withCause(cause))
    }
    pub fn withMessageAndCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self(SAMException::withMessageAndCause(message, cause))
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.0.getMessage()
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.0.getCause()
    }
    pub fn getClassName(&self) -> &'static str {
        match self.0.getClassName() {
            "java.util.NoSuchElementException" => "java.util.NoSuchElementException",
            _ => "htsjdk.samtools.util.DateParser$InvalidDateException",
        }
    }
    pub fn toString(&self) -> String {
        match self.getMessage() {
            Some(message) => format!("{}: {message}", self.getClassName()),
            None => self.getClassName().to_owned(),
        }
    }
}

impl fmt::Display for InvalidDateException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .unwrap_or_else(|| match self.getClassName() {
                    "java.util.NoSuchElementException" => "NoSuchElementException",
                    _ => "InvalidDateException",
                }),
        )
    }
}
impl Error for InvalidDateException {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.getCause()
    }
}

const MILLIS_PER_DAY: i64 = 86_400_000;
const EPOCH_DAY: i64 = 2_440_588;
const CUTOVER: i64 = 2_299_161;

// Calendar normalizes out-of-range fields. Java's default GregorianCalendar
// uses the Julian calendar before the 15 October 1582 cutover.
pub(super) fn midnight(year: i64, month: i64, day: i64) -> i64 {
    calendar_millis(year, month, day, 0)
}

fn calendar_millis(year: i64, month: i64, day: i64, clock: i64) -> i64 {
    // GregorianCalendar chooses the Julian calendar unconditionally for
    // input years before 1582. In the cutover year the day carry from all
    // time fields belongs to the decision, before applying a zone offset.
    let before_cutover_year = year < 1582;
    let year = year + (month - 1).div_euclid(12);
    let month = (month - 1).rem_euclid(12) + 1;
    let shift = (14 - month) / 12;
    let y = year + 4800 - shift;
    let m = month + 12 * shift - 3;
    let base = day + (153 * m + 2) / 5 + 365 * y + y.div_euclid(4);
    let gregorian = base - y.div_euclid(100) + y.div_euclid(400) - 32045;
    let julian_day =
        if !before_cutover_year && gregorian + clock.div_euclid(MILLIS_PER_DAY) >= CUTOVER {
            gregorian
        } else {
            base - 32083
        };
    (julian_day - EPOCH_DAY)
        .wrapping_mul(MILLIS_PER_DAY)
        .wrapping_add(clock)
}

pub(super) fn date_parts(ms: i64) -> [i64; 7] {
    date_parts_in_zone(ms, 0)
}

// Applying a zone to a valid Java instant can move local time outside the
// signed millisecond range. Carry the offset into the day in that case.
pub(super) fn local_day_and_millis(ms: i64, minutes_east: i32) -> (i64, i64) {
    let delta = i64::from(minutes_east) * 60_000;
    if let Some(local) = ms.checked_add(delta) {
        return (
            local.div_euclid(MILLIS_PER_DAY),
            local.rem_euclid(MILLIS_PER_DAY),
        );
    }
    let shifted = ms.rem_euclid(MILLIS_PER_DAY) + delta;
    (
        ms.div_euclid(MILLIS_PER_DAY) + shifted.div_euclid(MILLIS_PER_DAY),
        shifted.rem_euclid(MILLIS_PER_DAY),
    )
}

pub(super) fn date_parts_in_zone(ms: i64, minutes_east: i32) -> [i64; 7] {
    let (days, millis) = local_day_and_millis(ms, minutes_east);
    let jdn = days + EPOCH_DAY;
    let (b, c) = if jdn >= CUTOVER {
        let a = jdn + 32044;
        let b = (4 * a + 3).div_euclid(146097);
        (b, a - (146097 * b).div_euclid(4))
    } else {
        (0, jdn + 32082)
    };
    let d = (4 * c + 3).div_euclid(1461);
    let e = c - (1461 * d).div_euclid(4);
    let m = (5 * e + 2) / 153;
    let day = e - (153 * m + 2) / 5 + 1;
    let month = m + 3 - 12 * (m / 10);
    let year = 100 * b + d - 4800 + m / 10;
    [
        if year <= 0 { 1 - year } else { year },
        month,
        day,
        millis / 3_600_000,
        millis / 60_000 % 60,
        millis / 1000 % 60,
        millis % 1000,
    ]
}

// Preserve delimiters as separate tokens, including trailing separators.
struct Tokens<'a>(&'a str);
impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<Self::Item> {
        if self.0.is_empty() {
            return None;
        }
        let len = self
            .0
            .find(['-', 'T', ':', '.', '+', 'Z'])
            .unwrap_or(self.0.len())
            .max(1);
        let (token, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(token)
    }
}

fn integer(token: &str) -> Result<i64, InvalidDateException> {
    FormatUtil::new()
        .parseInt(token)
        .map(i64::from)
        .map_err(|e| InvalidDateException::withMessage(format!("[{e}] is not an integer")))
}

fn check(tokens: &mut Tokens<'_>, expected: &str) -> Result<bool, InvalidDateException> {
    match tokens.next() {
        None => Ok(false),
        Some(s) if s == expected => Ok(true),
        _ => Err(InvalidDateException::withMessage(format!(
            "Missing [{expected}]"
        ))),
    }
}

/// Parse ISO 8601 timestamps to Java Date's signed milliseconds from the
/// Unix epoch. Omitted components use the defaults of a cleared UTC calendar.
#[derive(Clone, Copy, Debug, Default)]
pub struct DateParser;
impl DateParser {
    pub const fn new() -> Self {
        Self
    }
    pub fn parse(input: &str) -> Result<i64, InvalidDateException> {
        let mut tokens = Tokens(input);
        let mut fields = [1970, 1, 1, 0, 0];
        for (slot, separator) in fields.iter_mut().zip(["", "-", "-", "T", ":"]) {
            if !separator.is_empty() && !check(&mut tokens, separator)? {
                break;
            }
            let Some(token) = tokens.next() else {
                break;
            };
            *slot = integer(token)?;
        }
        let [year, month, day, hour, minute] = fields;
        let at = |clock| calendar_millis(year, month, day, clock);
        let mut time = (hour * 60 + minute) * 60_000;
        let Some(mut token) = tokens.next() else {
            return Ok(at(time));
        };
        if token == ":" {
            let second = tokens
                .next()
                .ok_or_else(|| InvalidDateException::withMessage("No secondes specified"))?;
            time = time.wrapping_add(integer(second)? * 1000);
            let Some(next) = tokens.next() else {
                return Ok(at(time));
            };
            token = next;
            if token == "." {
                // A final dot without a token exposes StringTokenizer's
                // NoSuchElementException rather than a numeric parse error.
                let fraction = tokens
                    .next()
                    .ok_or_else(|| InvalidDateException(SAMException::noSuchElement(None)))?;
                let millis = if let Some(prefix) = fraction.get(..3).filter(|p| p.is_ascii()) {
                    integer(prefix)?
                } else {
                    // Java pads and truncates UTF-16 units. When truncation
                    // splits a pair, UTF-8 diagnostics encode that unit as '?'.
                    let units = fraction.encode_utf16().chain([u16::from(b'0'); 2]).take(3);
                    let text: String = char::decode_utf16(units)
                        .map(|c| c.unwrap_or('?'))
                        .collect();
                    integer(&text)?
                };
                time = time.wrapping_add(millis);
                let Some(next) = tokens.next() else {
                    return Ok(at(time));
                };
                token = next;
            }
        }
        let sign = match token {
            "Z" => return Ok(at(time)),
            "+" => 1,
            "-" => -1,
            _ => return Err(InvalidDateException::withMessage("only Z, + or - allowed")),
        };
        let mut h = integer(
            tokens
                .next()
                .ok_or_else(|| InvalidDateException::withMessage("Missing hour field"))?,
        )?;
        let minute_token = if check(&mut tokens, ":")? {
            tokens.next()
        } else {
            None
        };
        let m = if let Some(token) = minute_token {
            integer(token)?
        } else if h >= 100 {
            let minutes = h % 100;
            h /= 100;
            minutes
        } else {
            0
        };
        Ok(at(time).wrapping_sub(sign * (h * 60 + m) * 60_000))
    }

    /// The reference formatter writes centiseconds and an unpadded year.
    pub fn getIsoDate(milliseconds: i64) -> String {
        let [y, m, d, h, min, s, ms] = date_parts(milliseconds);
        use std::fmt::Write;
        // At most nine year digits for Java Date plus the 19-byte suffix.
        let mut out = String::with_capacity(28);
        write!(out, "{y}").expect("writing to a String");
        for (prefix, field) in [
            ('-', m),
            ('-', d),
            ('T', h),
            (':', min),
            (':', s),
            ('.', ms / 10),
        ] {
            out.push(prefix);
            two_digit(&mut out, field);
        }
        out.push('Z');
        out
    }
}

fn two_digit(out: &mut String, value: i64) {
    debug_assert!((0..100).contains(&value));
    out.push(char::from(b'0' + (value / 10) as u8));
    out.push(char::from(b'0' + (value % 10) as u8));
}
