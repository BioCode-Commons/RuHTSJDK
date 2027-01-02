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

//! Adjacent-record order validation with the comparator for each SAM sort order.
#![allow(non_snake_case)]

use super::{
    SAMRecord, SAMRecordComparator, SAMRecordCoordinateComparator, SAMRecordDuplicateComparator,
    SAMRecordError, SAMRecordQueryNameComparator, SortOrder,
};
use std::borrow::Borrow;

impl SortOrder {
    /// Obtain fresh comparator state on every call, including new library
    /// identifier assignments for the duplicate ordering.
    pub(crate) fn getComparatorInstance(
        self,
    ) -> Option<Box<dyn SAMRecordComparator + Send + Sync>> {
        match self {
            Self::unknown | Self::unsorted => None,
            Self::queryname => Some(Box::new(SAMRecordQueryNameComparator)),
            Self::coordinate => Some(Box::new(SAMRecordCoordinateComparator)),
            Self::duplicate => Some(Box::new(SAMRecordDuplicateComparator::new())),
        }
    }
}

/// Accept borrowed records from a collection, or owned or shared records
/// when the upstream iterator cannot keep the previous record alive.
pub struct SAMSortOrderChecker<T = SAMRecord> {
    order: Option<SortOrder>,
    previous: Option<T>,
    comparator: Option<Box<dyn SAMRecordComparator + Send + Sync>>,
}
impl<T: Borrow<SAMRecord>> SAMSortOrderChecker<T> {
    pub fn new(order: impl Into<Option<SortOrder>>) -> Self {
        let order = order.into();
        Self {
            order,
            previous: None,
            comparator: order.and_then(SortOrder::getComparatorInstance),
        }
    }
    pub(super) fn checkAndReplace(
        &mut self,
        record: T,
    ) -> Result<(bool, Option<T>), SAMRecordError> {
        let Some(cmp) = self.comparator.as_ref() else {
            return Ok((true, None));
        };
        let sorted = match self.previous.as_ref() {
            None => true,
            Some(prev) => cmp.fileOrderCompare(prev.borrow(), record.borrow())? <= 0,
        };
        Ok((sorted, self.previous.replace(record)))
    }
    /// Even a record that violates the order becomes the next predecessor.
    pub fn isSorted(&mut self, record: T) -> Result<bool, SAMRecordError> {
        Ok(self.checkAndReplace(record)?.0)
    }
    pub fn getPreviousRecord(&self) -> Option<&SAMRecord> {
        self.previous.as_ref().map(Borrow::borrow)
    }
    pub fn getSortOrder(&self) -> Option<SortOrder> {
        self.order
    }
    pub fn getSortKey(&self, record: &SAMRecord) -> Result<Option<String>, SAMRecordError> {
        match self.order{
            Some(SortOrder::coordinate)=>Ok(Some(format!("{}:{}",record.getReferenceName(),record.getAlignmentStart()))),
            Some(SortOrder::queryname)=>Ok(record.getReadName().map(str::to_owned)),
            Some(_)=>record.getSAMString().map(Some),
            None=>Err(SAMRecordError::NullPointer(
                "Cannot invoke \"htsjdk.samtools.SAMFileHeader$SortOrder.ordinal()\" because \"this.sortOrder\" is null".into())),
        }
    }
}
