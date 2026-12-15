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

//! Date with second-resolution construction and fixed-offset ISO formatting.
#![allow(non_snake_case)]
use super::{date_parser::date_parts, DateParser, InvalidDateException};
use std::{cmp::Ordering, fmt};

/// Dates compare by instant. Formatting defaults to UTC and can be set to a
/// fixed offset in minutes east of UTC, independently of the host time zone.
#[derive(Clone, Copy, Debug)]
pub struct Iso8601Date {
    millis: i64,
    zone_minutes: i32,
}
impl Iso8601Date {
    pub fn new(input: &str) -> Result<Self, InvalidDateException> {
        DateParser::parse(input).map(Self::fromDate)
    }
    pub fn fromDate(milliseconds: i64) -> Self {
        Self {
            millis: milliseconds - milliseconds % 1000,
            zone_minutes: 0,
        }
    }
    pub fn withTimezoneOffset(mut self, minutes_east: i32) -> Self {
        self.zone_minutes = minutes_east;
        self
    }
    pub fn getTime(&self) -> i64 {
        self.millis
    }
    /// As in java.util.Date, direct updates keep fractional seconds.
    pub fn setTime(&mut self, milliseconds: i64) {
        self.millis = milliseconds;
    }
    pub fn after(&self, other: &Self) -> bool {
        self > other
    }
    pub fn before(&self, other: &Self) -> bool {
        self < other
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        self.cmp(other) as i32
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        (self.millis ^ (self.millis >> 32)) as i32
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl PartialEq for Iso8601Date {
    fn eq(&self, rhs: &Self) -> bool {
        self.millis == rhs.millis
    }
}
impl Eq for Iso8601Date {}
impl Ord for Iso8601Date {
    fn cmp(&self, rhs: &Self) -> Ordering {
        self.millis.cmp(&rhs.millis)
    }
}
impl PartialOrd for Iso8601Date {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        Some(self.cmp(rhs))
    }
}
impl fmt::Display for Iso8601Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let time = self
            .millis
            .wrapping_add(i64::from(self.zone_minutes) * 60_000);
        let [year, month, day, hour, minute, second, _] = date_parts(time);
        let sign = if self.zone_minutes < 0 { '-' } else { '+' };
        let offset = self.zone_minutes.unsigned_abs();
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{:02}{:02}",
            offset / 60,
            offset % 60
        )
    }
}
