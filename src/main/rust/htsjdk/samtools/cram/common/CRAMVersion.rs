//! Two-part CRAM versions. A release suffix after the second field is ignored.
#![allow(non_snake_case)]

use crate::htsjdk::beta::plugin::HtsVersion;
use std::{error::Error, fmt, str::FromStr};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CRAMVersionError {
    NumberFormatException(String),
    ArrayIndexOutOfBoundsException { index: usize, length: usize },
    NullPointerException,
}

impl CRAMVersionError {
    pub const fn exceptionClassName(&self) -> &'static str {
        match self {
            Self::NumberFormatException(_) => "NumberFormatException",
            Self::ArrayIndexOutOfBoundsException { .. } => "ArrayIndexOutOfBoundsException",
            Self::NullPointerException => "NullPointerException",
        }
    }
}

impl fmt::Display for CRAMVersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NumberFormatException(s) => write!(f, "For input string: \"{s}\""),
            Self::ArrayIndexOutOfBoundsException { index, length } => {
                write!(f, "Index {index} out of bounds for length {length}")
            }
            Self::NullPointerException => {
                f.write_str("Cannot invoke \"String.split(String)\" because \"version\" is null")
            }
        }
    }
}

impl Error for CRAMVersionError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct CRAMVersion {
    major: i32,
    minor: i32,
}

impl CRAMVersion {
    pub const fn new(major: i32, minor: i32) -> Self {
        Self { major, minor }
    }

    pub fn fromString(version: &str) -> Result<Self, CRAMVersionError> {
        let separators = ['.', '-', 'b'];
        let trimmed = version.trim_end_matches(separators);
        // Empty input has one empty field. A nonempty string consisting
        // exclusively of separators has none under Java's zero split limit.
        if trimmed.is_empty() && !version.is_empty() {
            return Err(CRAMVersionError::ArrayIndexOutOfBoundsException {
                index: 0,
                length: 0,
            });
        }
        let mut fields = trimmed.split(separators);
        let mut number = |index| {
            let field = fields
                .next()
                .ok_or(CRAMVersionError::ArrayIndexOutOfBoundsException {
                    index,
                    length: index,
                })?;
            HtsVersion::parseInt(field)
                .ok_or_else(|| CRAMVersionError::NumberFormatException(field.to_owned()))
        };
        // Parse the major field before checking whether the minor field exists.
        Ok(Self::new(number(0)?, number(1)?))
    }

    pub fn fromNullableString(version: Option<&str>) -> Result<Self, CRAMVersionError> {
        Self::fromString(version.ok_or(CRAMVersionError::NullPointerException)?)
    }

    pub const fn getMajor(&self) -> i32 {
        self.major
    }

    pub const fn getMinor(&self) -> i32 {
        self.minor
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    pub fn compareTo<'a>(&self, other: impl Into<Option<&'a Self>>) -> i32 {
        let Some(other) = other.into() else {
            return -1;
        };
        if self.major == other.major {
            self.minor.wrapping_sub(other.minor)
        } else {
            self.major.wrapping_sub(other.major)
        }
    }

    pub fn compatibleWith<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        self.compareTo(other) >= 0
    }

    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|value| value == self)
    }

    pub const fn hashCode(&self) -> i32 {
        31i32
            .wrapping_add(self.major)
            .wrapping_mul(31)
            .wrapping_add(self.minor)
    }
}

impl FromStr for CRAMVersion {
    type Err = CRAMVersionError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::fromString(s)
    }
}

impl fmt::Display for CRAMVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}
