//! Three-part HTS format and codec versions, including the newest-version sentinel.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::util::StringUtil;
use java_behavior::hash_map::JavaKey;
use std::{cmp::Ordering, fmt, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HtsVersion {
    major: i32,
    minor: i32,
    patch: i32,
}

impl HtsVersion {
    pub const NEWEST_VERSION: Self = Self::new(-1, -1, -1);

    pub const fn new(major: i32, minor: i32, patch: i32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Java String.split discards all trailing empty fields before checking arity.
    pub fn fromString(version: &str) -> Result<Self, String> {
        let mut fields = version.trim_end_matches('.').split('.');
        let (Some(a), Some(b), Some(c), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(format!(
                "Unable parse version string as major.minor.patch: '{version}'"
            ));
        };
        let number =
            |s| Self::parseInt(s).ok_or_else(|| format!("Can't parse version string: '{version}'"));
        Ok(Self::new(number(a)?, number(b)?, number(c)?))
    }

    pub fn fromNullableString(version: Option<&str>) -> Result<Self, String> {
        Self::fromString(version.ok_or("object cannot be null.")?)
    }

    /// Shared by the two version parsers. Integer.parseInt uses Character.digit
    /// on individual UTF-16 units and accepts only ASCII signs. Supplementary
    /// decimal digits are therefore invalid even if Unicode assigns them values.
    pub(crate) fn parseInt(s: &str) -> Option<i32> {
        if s.is_ascii() {
            return s.parse().ok();
        }
        let mut ascii = String::with_capacity(s.len());
        for (i, c) in s.chars().enumerate() {
            if i == 0 && matches!(c, '+' | '-') {
                ascii.push(c);
            } else {
                let digit = StringUtil::fromHexDigit(c).ok()?;
                if digit >= 10 {
                    return None;
                }
                ascii.push(char::from(b'0' + digit));
            }
        }
        ascii.parse().ok()
    }

    pub const fn getMajorVersion(&self) -> i32 {
        self.major
    }

    pub const fn getMinorVersion(&self) -> i32 {
        self.minor
    }

    pub const fn getPatchVersion(&self) -> i32 {
        self.patch
    }

    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|value| value == self)
    }

    pub const fn hashCode(&self) -> i32 {
        self.major
            .wrapping_mul(31)
            .wrapping_add(self.minor)
            .wrapping_mul(31)
            .wrapping_add(self.patch)
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    /// Preserve the signed difference, including overflow, from the first
    /// differing component. This comparison is unsuitable for Rust Ord.
    pub const fn compareTo(&self, other: &Self) -> i32 {
        if self.major != other.major {
            self.major.wrapping_sub(other.major)
        } else if self.minor != other.minor {
            self.minor.wrapping_sub(other.minor)
        } else {
            self.patch.wrapping_sub(other.patch)
        }
    }

    pub fn compareToNullable(&self, other: Option<&Self>) -> Result<i32, String> {
        Ok(self.compareTo(other.ok_or("object cannot be null.")?))
    }
}

impl JavaKey for HtsVersion {
    fn hash_code(&self) -> i32 {
        self.hashCode()
    }
    fn equals(&self, other: &Self) -> bool {
        self == other
    }
    fn compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(self.compareTo(other).cmp(&0))
    }
}

impl FromStr for HtsVersion {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::fromString(s)
    }
}

impl fmt::Display for HtsVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}
