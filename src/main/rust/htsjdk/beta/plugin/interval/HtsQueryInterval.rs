//! The plugin interval keeps the query name and unmodified 64-bit coordinates.
#![allow(non_snake_case)]

use super::{HtsInterval, HtsIntervalError};
use crate::htsjdk::samtools::{QueryInterval, SAMSequenceDictionary};

#[derive(Clone, Debug)]
pub struct HtsQueryInterval {
    name: Option<String>,
    start: i64,
    end: i64,
}

impl HtsQueryInterval {
    pub fn new<'a>(query_name: impl Into<Option<&'a str>>, start: i64, end: i64) -> Self {
        Self {
            name: query_name.into().map(str::to_owned),
            start,
            end,
        }
    }
    pub fn fromQueryInterval<'a>(
        interval: &QueryInterval,
        dictionary: impl Into<Option<&'a SAMSequenceDictionary>>,
    ) -> Result<Self, HtsIntervalError> {
        let dict = dictionary
            .into()
            .ok_or_else(|| HtsIntervalError::missing("a valid sequence dictionary is required"))?;
        let index = interval.referenceIndex;
        let sequence = dict.getSequenceByIndex(index).ok_or_else(|| {
            HtsIntervalError::missing(format!(
                "query index {index} is not present in the provided dictionary"
            ))
        })?;
        let contig = sequence.getContig().ok_or_else(|| {
            HtsIntervalError::missing(format!(
                "contig name for index {index} is not present in the provided dictionary"
            ))
        })?;
        Ok(Self::new(
            contig,
            i64::from(interval.start),
            i64::from(interval.end),
        ))
    }
    pub fn getQueryName(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn getStart(&self) -> i64 {
        self.start
    }
    pub fn getEnd(&self) -> i64 {
        self.end
    }
}

impl HtsInterval for HtsQueryInterval {
    fn getQueryName(&self) -> Option<&str> {
        Self::getQueryName(self)
    }
    fn getStart(&self) -> i64 {
        Self::getStart(self)
    }
    fn getEnd(&self) -> i64 {
        Self::getEnd(self)
    }
}
