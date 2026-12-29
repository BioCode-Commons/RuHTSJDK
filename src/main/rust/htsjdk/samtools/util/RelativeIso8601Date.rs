//! A fixed ISO date or a lazy NOW value. Formatting a lazy value does not
//! resolve it. The first time query freezes the underlying millisecond.
#![allow(non_snake_case)]

use super::{date_parser::date_parts, log::now_millis, InvalidDateException, Iso8601Date};
use std::{cmp::Ordering, fmt, sync::OnceLock};

#[derive(Debug)]
pub struct RelativeIso8601Date {
    millis: OnceLock<i64>,
    zone_minutes: Option<i32>,
}

impl RelativeIso8601Date {
    pub const LAZY_NOW_LABEL: &'static str = "NOW";

    pub fn generateLazyNowInstance() -> Self {
        Self {
            millis: OnceLock::new(),
            zone_minutes: None,
        }
    }
    pub fn new(input: &str) -> Result<Self, InvalidDateException> {
        if input == Self::LAZY_NOW_LABEL {
            Ok(Self::generateLazyNowInstance())
        } else {
            Iso8601Date::new(input).map(|date| Self::fromDate(date.getTime()))
        }
    }
    pub fn fromDate(milliseconds: i64) -> Self {
        let millis = Iso8601Date::fromDate(milliseconds).getTime();
        Self {
            millis: OnceLock::from(millis),
            zone_minutes: None,
        }
    }
    pub fn withTimezoneOffset(mut self, minutes_east: i32) -> Self {
        self.zone_minutes = Some(minutes_east);
        self
    }
    pub fn getTime(&self) -> i64 {
        *self.millis.get_or_init(now_millis)
    }
    pub fn after(&self, when: &Self) -> bool {
        self > when
    }
    pub fn before(&self, when: &Self) -> bool {
        self < when
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        self.cmp(other) as i32
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        let value = self.getTime();
        (value ^ (value >> 32)) as i32
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }

    fn offset(&self) -> i64 {
        Iso8601Date::offsetAt(self.zone_minutes, self.getTime())
    }
    fn local_millis(&self) -> i64 {
        self.getTime().wrapping_add(self.offset())
    }
    pub fn getDate(&self) -> i32 {
        date_parts(self.local_millis())[2] as i32
    }
    pub fn getDay(&self) -> i32 {
        (self.local_millis().div_euclid(86_400_000) + 4).rem_euclid(7) as i32
    }
    pub fn getHours(&self) -> i32 {
        date_parts(self.local_millis())[3] as i32
    }
    pub fn getMinutes(&self) -> i32 {
        date_parts(self.local_millis())[4] as i32
    }
    pub fn getMonth(&self) -> i32 {
        date_parts(self.local_millis())[1] as i32 - 1
    }
    pub fn getSeconds(&self) -> i32 {
        date_parts(self.local_millis())[5] as i32
    }
    pub fn getTimezoneOffset(&self) -> i32 {
        (-self.offset() / 60_000) as i32
    }
    pub fn getYear(&self) -> i32 {
        date_parts(self.local_millis())[0] as i32 - 1900
    }

    // Java's deprecated setters all reject mutation, even on a lazy value.
    pub fn setDate(&mut self, _date: i32) -> Result<(), &'static str> {
        unsupported()
    }
    pub fn setHours(&mut self, _hours: i32) -> Result<(), &'static str> {
        unsupported()
    }
    pub fn setMinutes(&mut self, _minutes: i32) -> Result<(), &'static str> {
        unsupported()
    }
    pub fn setMonth(&mut self, _month: i32) -> Result<(), &'static str> {
        unsupported()
    }
    pub fn setSeconds(&mut self, _seconds: i32) -> Result<(), &'static str> {
        unsupported()
    }
    pub fn setTime(&mut self, _time: i64) -> Result<(), &'static str> {
        unsupported()
    }
    pub fn setYear(&mut self, _year: i32) -> Result<(), &'static str> {
        unsupported()
    }
}

fn unsupported() -> Result<(), &'static str> {
    Err("java.lang.UnsupportedOperationException")
}
impl Clone for RelativeIso8601Date {
    fn clone(&self) -> Self {
        Self {
            millis: OnceLock::from(self.getTime()),
            zone_minutes: self.zone_minutes,
        }
    }
}
impl fmt::Display for RelativeIso8601Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(&millis) = self.millis.get() {
            let mut date = Iso8601Date::fromDate(millis);
            if let Some(minutes) = self.zone_minutes {
                date = date.withTimezoneOffset(minutes);
            }
            date.setTime(millis);
            fmt::Display::fmt(&date, f)
        } else {
            f.write_str(Self::LAZY_NOW_LABEL)
        }
    }
}
impl PartialEq for RelativeIso8601Date {
    fn eq(&self, other: &Self) -> bool {
        self.getTime() == other.getTime()
    }
}
impl Eq for RelativeIso8601Date {}
impl PartialOrd for RelativeIso8601Date {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for RelativeIso8601Date {
    fn cmp(&self, other: &Self) -> Ordering {
        self.getTime().cmp(&other.getTime())
    }
}
