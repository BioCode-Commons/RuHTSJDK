//! Query defaults for plugin decoders. List, single-interval, coordinate and
//! string overloads have distinct Rust names to preserve virtual dispatch.
#![allow(non_snake_case)]

use super::{HtsInterval, HtsQueryInterval, HtsQueryRule};
use crate::htsjdk::{
    beta::exception::HtsjdkUnsupportedOperationException, samtools::util::CloseableIterator,
};
use std::fmt;

#[derive(Debug)]
pub enum HtsQueryError {
    NotQueryable,
    Unsupported(HtsjdkUnsupportedOperationException),
}
impl HtsQueryError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::NotQueryable => "java.lang.IllegalArgumentException",
            Self::Unsupported(e) => e.getClassName(),
        }
    }
    pub fn getMessage(&self) -> Option<&str> {
        match self {
            Self::NotQueryable => Some("Decoder is not queryable"),
            Self::Unsupported(e) => e.getMessage(),
        }
    }
    fn unsupported(queryable: bool, message: &'static str) -> Self {
        if queryable {
            Self::Unsupported(HtsjdkUnsupportedOperationException::new(message))
        } else {
            Self::NotQueryable
        }
    }
}
impl fmt::Display for HtsQueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or_else(|| self.className()))
    }
}
impl std::error::Error for HtsQueryError {}

/// Opening a cursor and advancing it can each fail independently.
pub type HtsQueryResult<'a, R, E = HtsQueryError> =
    Result<Box<dyn CloseableIterator<Item = Result<R, E>> + 'a>, E>;

pub trait HtsQuery<R> {
    type Error: From<HtsQueryError>;

    fn iterator(&mut self) -> HtsQueryResult<'_, R, Self::Error>;
    fn isQueryable(&self) -> bool;
    fn hasIndex(&self) -> bool;

    fn queryString(&mut self, _query: &str) -> HtsQueryResult<'_, R, Self::Error> {
        Err(HtsQueryError::unsupported(
            self.isQueryable(),
            "query(string) not implemented for this decoder",
        )
        .into())
    }
    fn querySequence(
        &mut self,
        query_name: Option<&str>,
        start: i64,
        end: i64,
        rule: HtsQueryRule,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.queryInterval(&HtsQueryInterval::new(query_name, start, end), rule)
    }
    fn queryOverlappingSequence(
        &mut self,
        query_name: Option<&str>,
        start: i64,
        end: i64,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.queryOverlappingInterval(&HtsQueryInterval::new(query_name, start, end))
    }
    fn queryContainedSequence(
        &mut self,
        query_name: Option<&str>,
        start: i64,
        end: i64,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.queryContainedInterval(&HtsQueryInterval::new(query_name, start, end))
    }
    fn queryInterval(
        &mut self,
        interval: &dyn HtsInterval,
        rule: HtsQueryRule,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.query(&[interval], rule)
    }
    fn queryOverlappingInterval(
        &mut self,
        interval: &dyn HtsInterval,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.queryInterval(interval, HtsQueryRule::OVERLAPPING)
    }
    fn queryContainedInterval(
        &mut self,
        interval: &dyn HtsInterval,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.queryContained(&[interval])
    }
    fn query(
        &mut self,
        _intervals: &[&dyn HtsInterval],
        _rule: HtsQueryRule,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        Err(HtsQueryError::unsupported(
            self.isQueryable(),
            "query(intervals, queryRule) not implemented for this decoder",
        )
        .into())
    }
    fn queryOverlapping(
        &mut self,
        intervals: &[&dyn HtsInterval],
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.query(intervals, HtsQueryRule::OVERLAPPING)
    }
    fn queryContained(
        &mut self,
        intervals: &[&dyn HtsInterval],
    ) -> HtsQueryResult<'_, R, Self::Error> {
        self.query(intervals, HtsQueryRule::CONTAINED)
    }
    fn queryStart(
        &mut self,
        _query_name: Option<&str>,
        _start: i64,
    ) -> HtsQueryResult<'_, R, Self::Error> {
        Err(HtsQueryError::unsupported(
            self.isQueryable(),
            "queryStart not implemented for this decoder",
        )
        .into())
    }
}
