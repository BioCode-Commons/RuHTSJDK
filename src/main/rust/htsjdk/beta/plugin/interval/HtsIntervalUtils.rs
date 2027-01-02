//! Conversions between plugin intervals and 32-bit SAM coordinates.
#![allow(non_snake_case)]

use super::{HtsInterval, HtsQueryInterval};
use crate::htsjdk::samtools::{util::Interval, QueryInterval, SAMSequenceDictionary};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HtsIntervalError {
    IllegalArgument(String),
    UnknownFormatConversion,
}
impl HtsIntervalError {
    pub(super) fn missing(name: impl fmt::Display) -> Self {
        Self::IllegalArgument(format!("{name} cannot be null."))
    }
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::UnknownFormatConversion => "java.util.UnknownFormatConversionException",
        }
    }
    pub fn getMessage(&self) -> &str {
        match self {
            Self::IllegalArgument(message) => message,
            Self::UnknownFormatConversion => "Conversion = 'l'",
        }
    }
}
impl fmt::Display for HtsIntervalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl std::error::Error for HtsIntervalError {}
type Result<T> = std::result::Result<T, HtsIntervalError>;

/// A borrowed view of the original interval. Coordinates are narrowed only
/// when requested, so rendering the view also works for values outside i32.
/// Use toInterval to obtain a native Locatable after both checks succeed.
#[derive(Clone, Copy)]
pub struct HtsLocatable<'a>(&'a dyn HtsInterval);
impl HtsLocatable<'_> {
    pub fn getContig(&self) -> Option<&str> {
        self.0.getQueryName()
    }
    pub fn getStart(&self) -> Result<i32> {
        HtsIntervalUtils::toIntegerSafe(self.0.getStart())
    }
    pub fn getEnd(&self) -> Result<i32> {
        HtsIntervalUtils::toIntegerSafe(self.0.getEnd())
    }
    pub(crate) fn toInterval(&self) -> Result<Interval> {
        Ok(Interval::new(
            self.getContig(),
            self.getStart()?,
            self.getEnd()?,
        ))
    }
}
impl fmt::Display for HtsLocatable<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}-{}",
            self.0.getQueryName().unwrap_or("null"),
            self.0.getStart(),
            self.0.getEnd()
        )
    }
}

pub struct HtsIntervalUtils;
impl HtsIntervalUtils {
    pub fn toQueryInterval(
        interval: &dyn HtsInterval,
        dictionary: &SAMSequenceDictionary,
    ) -> Result<QueryInterval> {
        QueryInterval::new(
            dictionary.getSequenceIndex(interval.getQueryName()),
            Self::toIntegerSafe(interval.getStart())?,
            Self::toIntegerSafe(interval.getEnd())?,
        )
        .map_err(HtsIntervalError::IllegalArgument)
    }
    pub fn toLocatable(interval: &dyn HtsInterval) -> HtsLocatable<'_> {
        HtsLocatable(interval)
    }
    pub fn toLocatableList<I: HtsInterval>(intervals: &[I]) -> Vec<HtsLocatable<'_>> {
        intervals.iter().map(|i| Self::toLocatable(i)).collect()
    }
    pub(crate) fn toLocatableListNullable<I: HtsInterval>(
        intervals: Option<&[I]>,
    ) -> Result<Vec<HtsLocatable<'_>>> {
        Ok(Self::toLocatableList(intervals.ok_or_else(|| {
            HtsIntervalError::missing("interval list")
        })?))
    }
    pub fn toQueryIntervalArray<I: HtsInterval>(
        intervals: &[I],
        dictionary: &SAMSequenceDictionary,
    ) -> Result<Vec<QueryInterval>> {
        intervals
            .iter()
            .map(|i| Self::toQueryInterval(i, dictionary))
            .collect()
    }
    pub(crate) fn toQueryIntervalArrayNullable<I: HtsInterval>(
        intervals: Option<&[I]>,
        dictionary: Option<&SAMSequenceDictionary>,
    ) -> Result<Vec<QueryInterval>> {
        Self::toQueryIntervalArray(
            intervals.ok_or_else(|| HtsIntervalError::missing("interval list"))?,
            dictionary.ok_or_else(|| HtsIntervalError::missing("SAMSequenceDictionary"))?,
        )
    }
    pub fn fromQueryIntervalArray<'a>(
        intervals: &[QueryInterval],
        dictionary: impl Into<Option<&'a SAMSequenceDictionary>>,
    ) -> Result<Vec<HtsQueryInterval>> {
        let dictionary = dictionary.into();
        intervals
            .iter()
            .map(|q| HtsQueryInterval::fromQueryInterval(q, dictionary))
            .collect()
    }
    pub fn toIntegerSafe(coord: i64) -> Result<i32> {
        // The overflow handler in HTSJDK 5.0.0 formats a "%ld" placeholder.
        // Java Formatter fails on the 'l' before constructing its intended
        // IllegalArgumentException.
        i32::try_from(coord).map_err(|_| HtsIntervalError::UnknownFormatConversion)
    }
}
