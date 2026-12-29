//! Report SAM processing progress at INFO level.
#![allow(non_snake_case)]

use super::{
    super::{SAMRecord, SAMRecordError},
    AbstractProgressLogger, Log, ProgressLoggerInterface,
};
use std::ops::{Deref, DerefMut};

pub struct ProgressLogger {
    progress: AbstractProgressLogger<'static>,
}
impl ProgressLogger {
    pub fn new(log: Log) -> Self {
        Self::withFrequency(log, 1_000_000).expect("the default frequency is nonzero")
    }
    pub fn withFrequency(log: Log, n: i32) -> Result<Self, &'static str> {
        Self::withVerb(log, n, "Processed")
    }
    pub fn withVerb(log: Log, n: i32, verb: impl Into<String>) -> Result<Self, &'static str> {
        Self::withNames(log, n, verb, "records")
    }
    pub fn withNames(
        log: Log,
        n: i32,
        verb: impl Into<String>,
        noun: impl Into<String>,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            progress: AbstractProgressLogger::new(noun, verb, n, move |parts| log.info(parts))?,
        })
    }
    /// For a caller that never calls `log`, as in [`AbstractProgressLogger::withoutLog`].
    pub fn withoutLog(self) -> Self {
        Self {
            progress: self.progress.withoutLog(),
        }
    }
}
impl Deref for ProgressLogger {
    type Target = AbstractProgressLogger<'static>;
    fn deref(&self) -> &Self::Target {
        &self.progress
    }
}
impl DerefMut for ProgressLogger {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.progress
    }
}
impl ProgressLoggerInterface for ProgressLogger {
    fn recordPosition(&mut self, chrom: Option<&str>, position: i32) -> bool {
        self.progress.recordPosition(chrom, position)
    }
    fn record(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        self.progress.record(record)
    }
    fn reset(&mut self) {
        self.progress.reset();
    }
}
