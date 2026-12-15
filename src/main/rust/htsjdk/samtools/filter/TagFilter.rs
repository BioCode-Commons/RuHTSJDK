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

//! Include or exclude records by matching SAM attribute values.
#![allow(non_snake_case)]

use super::super::{SAMRecord, SAMRecordError, SAMTagValue};
use super::SamRecordFilter;

#[derive(Debug, Clone)]
pub struct TagFilter {
    tag: String,
    values: Vec<Option<SAMTagValue>>,
    includeReads: bool,
}

impl TagFilter {
    /// The single-value overload. None matches a missing tag.
    pub fn new(tag: impl Into<String>, value: impl Into<Option<SAMTagValue>>) -> Self {
        Self::withIncludeReads(tag, value, None)
    }

    pub fn withIncludeReads(
        tag: impl Into<String>,
        value: impl Into<Option<SAMTagValue>>,
        includeReads: impl Into<Option<bool>>,
    ) -> Self {
        Self::fromValuesWithIncludeReads(tag, [value.into()], includeReads)
    }

    pub fn fromValues<V: Into<Option<SAMTagValue>>>(
        tag: impl Into<String>,
        values: impl IntoIterator<Item = V>,
    ) -> Self {
        Self::fromValuesWithIncludeReads(tag, values, None)
    }

    /// The list overload takes ownership of the match values. A null
    /// includeReads argument defaults to excluding matching records.
    pub fn fromValuesWithIncludeReads<V: Into<Option<SAMTagValue>>>(
        tag: impl Into<String>,
        values: impl IntoIterator<Item = V>,
        includeReads: impl Into<Option<bool>>,
    ) -> Self {
        Self {
            tag: tag.into(),
            values: values.into_iter().map(Into::into).collect(),
            includeReads: includeReads.into().unwrap_or(false),
        }
    }

    /// Edit the owned match list between filter calls.
    pub fn valuesMut(&mut self) -> &mut Vec<Option<SAMTagValue>> {
        &mut self.values
    }
}

// List.contains uses Object.equals. Primitive Java arrays compare by
// identity even when their elements are identical.
fn same_value(left: Option<&SAMTagValue>, right: Option<&SAMTagValue>) -> bool {
    use SAMTagValue::*;
    match (left, right) {
        (Some(ByteArray(a)), Some(ByteArray(b))) => a.sharesStorage(b),
        (Some(ShortArray(a)), Some(ShortArray(b))) => a.sharesStorage(b),
        (Some(IntArray(a)), Some(IntArray(b))) => a.sharesStorage(b),
        (Some(FloatArray(a)), Some(FloatArray(b))) => a.sharesStorage(b),
        _ => left == right,
    }
}

impl SamRecordFilter for TagFilter {
    fn filterOut(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        let value = record.getAttribute(&self.tag)?;
        Ok(self.values.iter().any(|v| same_value(value, v.as_ref())) != self.includeReads)
    }

    fn filterOutPair(
        &mut self,
        first: &SAMRecord,
        second: &SAMRecord,
    ) -> Result<bool, SAMRecordError> {
        // A pair passes when either of its two reads passes.
        Ok(self.filterOut(first)? && self.filterOut(second)?)
    }
}
