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

use super::super::{SAMRecord, SAMRecordError as Error};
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
    pub fn getReadBase(&self) -> Result<i8, Error> {
        self.value(self.record.tryGetReadBases()?, "getReadBases")
    }
    pub fn getLength(&self) -> i32 {
        1
    }
    pub fn getReadName(&self) -> Result<Option<&str>, Error> {
        self.record.tryGetReadName()
    }
    pub fn getBaseQualities(&self) -> Result<Option<&[u8]>, Error> {
        self.record.tryGetBaseQualities()
    }
    pub fn getBaseQuality(&self) -> Result<i8, Error> {
        self.value(self.record.tryGetBaseQualities()?, "getBaseQualities")
    }
    fn value(&self, array: Option<&[u8]>, method: &str) -> Result<i8, Error> {
        let array=array.ok_or_else(||Error::NullPointer(format!("Cannot load from byte/boolean array because the return value of \"htsjdk.samtools.SAMRecord.{method}()\" is null")))?;
        array
            .get(self.offset as usize)
            .map(|&b| b as i8)
            .ok_or_else(|| {
                Error::Index(format!(
                    "Index {} out of bounds for length {}",
                    self.offset,
                    array.len()
                ))
            })
    }
    /// The protected validation helper used by edge records. Direct base
    /// access uses array bounds instead, as in AbstractRecordAndOffset.
    pub fn validateOffset(&self, offset: i32, array: &[u8]) -> Result<(), Error> {
        self.validate_for(offset, array, "AbstractRecordAndOffset")
    }
    pub(super) fn validate_for(&self, offset: i32, array: &[u8], class: &str) -> Result<(), Error> {
        if offset < 0 || offset as usize >= array.len() {
            let record = self.record.toString()?;
            return Err(Error::IllegalArgument(format!("The requested position is not covered by this {class} object. \n Offset = {offset} Array length = {}\n Record is: {record}",array.len())));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::EdgingRecordAndOffset;
    use super::*;
    use crate::htsjdk::samtools::{BAMRecordCodec, SAMFileHeader};

    /// Observed with HTSJDK: a getter of a damaged field throws what the getter of the record
    /// throws, not the exception for a missing array.
    #[test]
    fn a_damaged_field_is_reported_as_by_the_record() {
        let header = Arc::new(SAMFileHeader::new());
        let mut record = SAMRecord::new(None);
        record.setReadName("r");
        record.setReadString("ACGT");
        record.setBaseQualities(vec![30, 31, 32, 33]);
        let mut good = Vec::new();
        BAMRecordCodec::new(header.clone())
            .encodeTo(&mut record, &mut good)
            .unwrap();
        fn text<T: fmt::Debug>(result: Result<T, Error>) -> String {
            result.map_or_else(
                |e| format!("{}: {}", e.className(), e.getMessage()),
                |v| format!("{v:?}"),
            )
        }
        let array = "java.lang.ArrayIndexOutOfBoundsException";
        let negative = "java.lang.NegativeArraySizeException: -1";
        let name = "java.lang.StringIndexOutOfBoundsException: offset 0, count 199, length 8";
        let good_name = "Some(\"r\")";
        // Behind the 32 bytes of numbers there are "r\0", two bytes of bases and four of qualities.
        // The length of the name is at 8, that of the bases at 16.
        for (at, value, expected) in [
            (16, 4, [good_name, "Some([30, 31, 32, 33])", "32", "4"]),
            (
                16,
                5,
                [
                    good_name,
                    &format!("{array}: arraycopy: last source index 10 out of bounds for byte[8]"),
                    &format!("{array}: arraycopy: last source index 10 out of bounds for byte[8]"),
                    "4",
                ],
            ),
            (16, -1, [good_name, negative, negative, negative]),
            (
                8,
                200,
                [
                    name,
                    &format!("{array}: arraycopy: last source index 206 out of bounds for byte[8]"),
                    &format!("{array}: arraycopy: last source index 206 out of bounds for byte[8]"),
                    &format!("{array}: Index 200 out of bounds for length 8"),
                ],
            ),
        ] {
            let mut bytes = good.clone();
            let value = i32::to_le_bytes(value);
            let size = if at == 8 { 1 } else { 4 };
            bytes[4 + at..][..size].copy_from_slice(&value[..size]);
            let record = BAMRecordCodec::decode_spill(&mut &bytes[..], &header)
                .unwrap()
                .unwrap();
            let read = AbstractRecordAndOffset::new(record.clone(), 2);
            let [read_name, qualities, quality, base] = expected;
            assert_eq!(text(read.getReadName()), read_name);
            assert_eq!(text(read.getBaseQualities()), qualities);
            assert_eq!(text(read.getBaseQuality()), quality);
            assert_eq!(
                text(read.getReadBase()),
                if base == "4" { "71" } else { base }
            );
            match EdgingRecordAndOffset::createBeginRecord(record, 1, 0, 10) {
                Ok(begin) => assert_eq!(text(begin.getBaseQualityAt(11)), quality),
                Err(message) => {
                    assert_eq!(qualities, negative);
                    assert_eq!(
                        message,
                        "Block length cannot be larger than whole read length"
                    );
                }
            }
        }
        let read = AbstractRecordAndOffset::new(record, 4);
        let index = format!("{array}: Index 4 out of bounds for length 4");
        assert_eq!(text(read.getBaseQuality()), index);
        assert_eq!(text(read.getReadBase()), index);
        let mut empty = SAMRecord::new(None);
        empty.setReadBasesArray(None);
        let null = "java.lang.NullPointerException: Cannot load from byte/boolean array because \
            the return value of \"htsjdk.samtools.SAMRecord.getReadBases()\" is null";
        let read = AbstractRecordAndOffset::new(empty, 0);
        assert_eq!(text(read.getReadBase()), null);
    }
}
