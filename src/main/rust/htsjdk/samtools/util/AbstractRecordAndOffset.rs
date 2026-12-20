/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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

//! A shared SAM record and a zero-based position in its read.
#![allow(non_snake_case)]

use super::super::SAMRecord;
use std::{fmt, sync::Arc};

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum AlignmentType {
    Match,
    Insertion,
    Deletion,
}
impl AlignmentType {
    pub const fn values() -> [Self; 3] {
        [Self::Match, Self::Insertion, Self::Deletion]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Match => "Match",
            Self::Insertion => "Insertion",
            Self::Deletion => "Deletion",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().into_iter().find(|t|t.name()==name)
            .ok_or_else(||format!("No enum constant htsjdk.samtools.util.AbstractRecordAndOffset.AlignmentType.{name}"))
    }
}
impl fmt::Display for AlignmentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone)]
pub struct AbstractRecordAndOffset {
    record: Arc<SAMRecord>,
    offset: i32,
    alignment_type: AlignmentType,
}

impl AbstractRecordAndOffset {
    pub fn new(record: impl Into<Arc<SAMRecord>>, offset: i32) -> Self {
        Self::withAlignmentType(record, offset, AlignmentType::Match)
    }
    pub fn withAlignmentType(
        record: impl Into<Arc<SAMRecord>>,
        offset: i32,
        alignment_type: AlignmentType,
    ) -> Self {
        Self {
            record: record.into(),
            offset,
            alignment_type,
        }
    }
    pub fn getOffset(&self) -> i32 {
        self.offset
    }
    pub fn getRecord(&self) -> &SAMRecord {
        &self.record
    }
    pub fn getAlignmentType(&self) -> AlignmentType {
        self.alignment_type
    }
    pub fn getReadBase(&self) -> Result<i8, String> {
        self.value(
            self.record.tryGetReadBases().map_err(|e| e.to_string())?,
            "getReadBases",
        )
    }
    pub fn getLength(&self) -> i32 {
        1
    }
    pub fn getReadName(&self) -> Option<&str> {
        self.record.getReadName()
    }
    pub fn getBaseQualities(&self) -> Option<&[u8]> {
        self.record.getBaseQualities()
    }
    pub fn getBaseQuality(&self) -> Result<i8, String> {
        self.value(
            self.record
                .tryGetBaseQualities()
                .map_err(|e| e.to_string())?,
            "getBaseQualities",
        )
    }
    fn value(&self, array: Option<&[u8]>, method: &str) -> Result<i8, String> {
        let array=array.ok_or_else(||format!("Cannot load from byte/boolean array because the return value of \"htsjdk.samtools.SAMRecord.{method}()\" is null"))?;
        array
            .get(self.offset as usize)
            .map(|&b| b as i8)
            .ok_or_else(|| {
                format!(
                    "Index {} out of bounds for length {}",
                    self.offset,
                    array.len()
                )
            })
    }
    /// The protected validation helper used by edge records. Direct base
    /// access uses array bounds instead, as in AbstractRecordAndOffset.
    pub fn validateOffset(&self, offset: i32, array: &[u8]) -> Result<(), String> {
        self.validate_for(offset, array, "AbstractRecordAndOffset")
    }
    pub(super) fn validate_for(
        &self,
        offset: i32,
        array: &[u8],
        class: &str,
    ) -> Result<(), String> {
        if offset < 0 || offset as usize >= array.len() {
            let record = self.record.toString().map_err(|e| e.to_string())?;
            return Err(format!("The requested position is not covered by this {class} object. \n Offset = {offset} Array length = {}\n Record is: {record}",array.len()));
        }
        Ok(())
    }
}
