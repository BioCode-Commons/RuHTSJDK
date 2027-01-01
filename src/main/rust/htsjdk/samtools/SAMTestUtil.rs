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

//! Compatibility assertions used by downstream callers. The original pair
//! check rejects *different* mapped strand values. The original read check
//! dereferences a null list for a valid read. Both outcomes are retained.
#![allow(non_snake_case)]

use super::{SAMRecord, SAMRecordError};
use std::{
    fmt,
    io::{self, Write},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SanityCheckFailedException(String);
impl SanityCheckFailedException {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
    pub fn getMessage(&self) -> &str {
        &self.0
    }
    pub fn getClassName(&self) -> &'static str {
        "htsjdk.samtools.SAMTestUtil$SanityCheckFailedException"
    }
}
impl fmt::Display for SanityCheckFailedException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for SanityCheckFailedException {}

#[derive(Debug)]
pub enum SAMTestError {
    Failed(SanityCheckFailedException),
    Record(SAMRecordError),
    Output(io::Error),
}
impl SAMTestError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Failed(e) => e.getClassName(),
            Self::Record(e) => e.className(),
            Self::Output(_) => "java.io.IOException",
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
    fn failure(message: impl Into<String>) -> Self {
        Self::Failed(SanityCheckFailedException::new(message))
    }
}
impl fmt::Display for SAMTestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed(e) => fmt::Display::fmt(e, f),
            Self::Record(e) => fmt::Display::fmt(e, f),
            Self::Output(e) => fmt::Display::fmt(e, f),
        }
    }
}
impl std::error::Error for SAMTestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Failed(e) => Some(e),
            Self::Record(e) => Some(e),
            Self::Output(e) => Some(e),
        }
    }
}
impl From<SAMRecordError> for SAMTestError {
    fn from(value: SAMRecordError) -> Self {
        Self::Record(value)
    }
}

#[derive(Default, Debug, Copy, Clone)]
pub struct SAMTestUtil;
impl SAMTestUtil {
    pub const fn new() -> Self {
        Self
    }
    pub fn assertPairValid(
        &self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<(), SAMTestError> {
        let a = first.getReadName();
        let b = second.getReadName();
        if a != b {
            return Err(SAMTestError::failure(format!(
                "\"{}\" does not equal \"{}\"",
                a.unwrap_or("null"),
                b.unwrap_or("null")
            )));
        }
        if !first.getFirstOfPairFlag()? || !second.getSecondOfPairFlag()? {
            return Err(SAMTestError::failure("The condition is false"));
        }
        if second.getFirstOfPairFlag()? || first.getSecondOfPairFlag()? {
            return Err(SAMTestError::failure("The condition is true"));
        }
        if !first.getReadUnmappedFlag() && !second.getReadUnmappedFlag() {
            let a = first.getReadNegativeStrandFlag();
            let b = second.getReadNegativeStrandFlag();
            if a != b {
                return Err(SAMTestError::failure(format!(
                    "\"{a}\" and \"{b}\" are not the same object"
                )));
            }
        }
        Ok(())
    }
    pub fn assertReadValid<'r>(read: impl Into<Option<&'r SAMRecord>>) -> Result<(), SAMTestError> {
        Self::assertReadValidTo(read, io::stdout().lock())
    }
    /// Route the diagnostic lines to an explicitly selected destination.
    pub(crate) fn assertReadValidTo<'r>(
        read: impl Into<Option<&'r SAMRecord>>,
        mut out: impl Write,
    ) -> Result<(), SAMTestError> {
        let read = read
            .into()
            .ok_or_else(|| SAMRecordError::IllegalArgument("SAMRecord is null".into()))?;
        let errors = read.isValidFirstOnly(false)?.ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot invoke \"java.util.List.isEmpty()\" because \"errors\" is null".into(),
            )
        })?;
        for error in &errors {
            writeln!(out, "{error}").map_err(SAMTestError::Output)?;
        }
        if !errors.is_empty() {
            return Err(SAMTestError::failure("The condition is false"));
        }
        Ok(())
    }
}
