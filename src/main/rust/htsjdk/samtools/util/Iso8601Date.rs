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
use std::{cmp::Ordering, fmt, sync::RwLock};

/// Seconds east of UTC at an instant, given in milliseconds. Zones had offsets with odd seconds
/// until 1972.
pub type LocalOffset = fn(i64) -> i32;
static LOCAL_OFFSET: RwLock<Option<LocalOffset>> = RwLock::new(None);
/// The short name of the local time zone, for its daylight time or its standard time.
pub type LocalName = fn(bool) -> &'static str;
static LOCAL_NAME: RwLock<Option<LocalName>> = RwLock::new(None);

/// Dates compare by instant. Formatting uses the offset of the date if it has one, and otherwise
/// the default time zone, which is UTC until [`Iso8601Date::setDefaultTimezone`] is called.
#[derive(Clone, Copy, Debug)]
pub struct Iso8601Date {
    millis: i64,
    zone_minutes: Option<i32>,
}
impl Iso8601Date {
    pub fn new(input: &str) -> Result<Self, InvalidDateException> {
        DateParser::parse(input).map(Self::fromDate)
    }
    pub fn fromDate(milliseconds: i64) -> Self {
        Self {
            millis: milliseconds - milliseconds % 1000,
            zone_minutes: None,
        }
    }
    pub fn withTimezoneOffset(mut self, minutes_east: i32) -> Self {
        self.zone_minutes = Some(minutes_east);
        self
    }
    /// Java formats a date in the default time zone of the JVM. This library does not read the
    /// host's time zone; an application that wants local time passes the rule here, once for all
    /// dates, among them the DT fields of the headers that the readers normalize.
    /// Plain dates in metrics and the times of log messages follow it too.
    ///
    /// ```
    /// use ruhtsjdk::htsjdk::samtools::util::{FormatUtil, Iso8601Date};
    /// let date = Iso8601Date::new("2020-07-01T02:00:00Z").unwrap();
    /// assert_eq!(date.toString(), "2020-07-01T02:00:00+0000");
    /// // New York, for the two half-years of 2020 that this example needs.
    /// Iso8601Date::setDefaultTimezone(Some(|millis| {
    ///     let summer = 1_583_650_800_000..1_604_210_400_000;
    ///     (if summer.contains(&millis) { -4 } else { -5 }) * 3600
    /// }));
    /// assert_eq!(date.toString(), "2020-06-30T22:00:00-0400");
    /// let format = FormatUtil::new();
    /// assert_eq!(format.formatDate(date.getTime()), "2020-06-30");
    /// // 00:00 in New York before and after the change of 1 November.
    /// assert_eq!(format.parseDate("2020-11-01"), Ok(1_604_203_200_000));
    /// assert_eq!(format.parseDate("2020-11-02"), Ok(1_604_293_200_000));
    /// ```
    pub fn setDefaultTimezone(offset: Option<LocalOffset>) {
        *LOCAL_OFFSET.write().unwrap_or_else(|e| e.into_inner()) = offset;
    }
    /// The short names of the default time zone, such as `EDT` for daylight time (`true`) and
    /// `EST`. Only the text of a `Date` in a script filter shows them. Without this function the
    /// name is `UTC` if there is no default time zone, and missing otherwise.
    pub fn setDefaultTimezoneName(name: Option<LocalName>) {
        *LOCAL_NAME.write().unwrap_or_else(|e| e.into_inner()) = name;
    }
    pub(in crate::htsjdk::samtools) fn defaultTimezoneName(daylight: bool) -> &'static str {
        let name = *LOCAL_NAME.read().unwrap_or_else(|e| e.into_inner());
        let offset = *LOCAL_OFFSET.read().unwrap_or_else(|e| e.into_inner());
        match (name, offset) {
            (Some(name), _) => name(daylight),
            (None, None) => "UTC",
            (None, Some(_)) => "",
        }
    }
    /// The milliseconds east of UTC at an instant: by the given offset or in the default time zone.
    pub(in crate::htsjdk::samtools) fn offsetAt(
        zone_minutes: Option<i32>,
        milliseconds: i64,
    ) -> i64 {
        if let Some(minutes) = zone_minutes {
            return i64::from(minutes) * 60_000;
        }
        let offset = *LOCAL_OFFSET.read().unwrap_or_else(|e| e.into_inner());
        offset.map_or(0, |offset| i64::from(offset(milliseconds)) * 1000)
    }
    /// The instant at which clocks in the default time zone show a time, given as if it were UTC.
    /// Of an hour that comes twice this is the second one; a skipped one moves forward.
    pub(super) fn fromLocalTime(local: i64) -> i64 {
        const DAY: i64 = 86_400_000;
        let offset = |instant| Self::offsetAt(None, instant);
        let near = [local.wrapping_sub(DAY), local.wrapping_add(DAY)];
        let [a, b] = near.map(|instant| local.wrapping_sub(offset(instant)));
        let exact = |instant: i64| instant.wrapping_add(offset(instant)) == local;
        match (exact(a), exact(b)) {
            (true, false) => a,
            (false, true) => b,
            _ => a.max(b),
        }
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
        let offset = Self::offsetAt(self.zone_minutes, self.millis);
        let [year, month, day, hour, minute, second, _] =
            date_parts(self.millis.wrapping_add(offset));
        let sign = if offset < 0 { '-' } else { '+' };
        // Without the odd seconds, as in Java.
        let offset = offset.unsigned_abs() / 60_000;
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{:02}{:02}",
            offset / 60,
            offset % 60
        )
    }
}
