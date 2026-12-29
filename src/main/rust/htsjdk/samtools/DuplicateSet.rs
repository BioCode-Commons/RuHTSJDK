/*
 * The MIT License
 *
 * Copyright (c) 2015 The Broad Institute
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

//! A set of duplicate records with lazy sorting and flag updates.
#![allow(non_snake_case)]

use super::{
    SAMAttributeError, SAMRecord, SAMRecordComparator, SAMRecordDuplicateComparator, SAMRecordError,
};
use std::sync::{Arc, OnceLock};

type SetResult<T> = Result<T, SAMRecordError>;

#[derive(Debug)]
pub struct DuplicateSet {
    records: Vec<SAMRecord>,
    comparator: Arc<SAMRecordDuplicateComparator>,
    representative: Option<usize>,
    needs_sorting: bool,
    set_duplicate_flag: bool,
}

impl Default for DuplicateSet {
    fn default() -> Self {
        Self::new()
    }
}
impl DuplicateSet {
    pub fn new() -> Self {
        Self::withDuplicateFlag(true)
    }
    pub fn withDuplicateFlag(set: bool) -> Self {
        static DEFAULT: OnceLock<Arc<SAMRecordDuplicateComparator>> = OnceLock::new();
        Self::withOptions(set, DEFAULT.get_or_init(Default::default).clone())
    }
    pub fn withComparator(comparator: impl Into<Arc<SAMRecordDuplicateComparator>>) -> Self {
        Self::withOptions(true, comparator)
    }
    pub fn withOptions(
        set: bool,
        comparator: impl Into<Arc<SAMRecordDuplicateComparator>>,
    ) -> Self {
        Self {
            records: Vec::with_capacity(1),
            comparator: comparator.into(),
            representative: None,
            needs_sorting: false,
            set_duplicate_flag: set,
        }
    }
    /// Add a record, returning the signed comparison result. Zero indicates
    /// membership. Use tryAdd to recover ownership of a rejected record.
    pub fn add(&mut self, record: SAMRecord) -> SetResult<i32> {
        Ok(self.tryAdd(record)?.0)
    }
    pub fn tryAdd(&mut self, record: SAMRecord) -> SetResult<(i32, Option<SAMRecord>)> {
        let better = if let Some(existing) = self.getRepresentative() {
            let cmp = self.comparator.duplicateSetCompare(existing, &record)?;
            if cmp != 0 {
                return Ok((cmp, Some(record)));
            }
            self.comparator.compare(existing, &record)? > 0
        } else {
            true
        };
        if better {
            self.representative = Some(self.records.len());
        }
        self.records.push(record);
        self.needs_sorting = true;
        Ok((0, None))
    }

    // Equivalence: EQH-DUPLICATE-SORT
    /// Stable sorting of indices keeps the original representative identifiable
    /// across moves. A comparison error leaves the input order untouched.
    fn sort(&mut self) -> SetResult<()> {
        let Some(mut representative) = self.representative else {
            return Ok(());
        };
        let n = self.records.len();
        if n > 1 {
            let mut order: Vec<usize> = (0..n).collect();
            let mut scratch = vec![0usize; n];
            stable_order(&self.records, &self.comparator, &mut order, &mut scratch)?;
            for (to, from) in order.into_iter().enumerate() {
                scratch[from] = to;
            }
            representative = scratch[representative];
            for i in 0..n {
                while scratch[i] != i {
                    let j = scratch[i];
                    self.records.swap(i, j);
                    scratch.swap(i, j);
                }
            }
            self.representative = Some(representative);
        }
        if self.set_duplicate_flag {
            // Still read and check the name at the same points. Only a
            // different member can require a copy across a flag update.
            let name = self.records[representative].tryGetReadName()?;
            let name = name.filter(|_| n > 1).map(str::to_owned);
            for r in &mut self.records {
                if r.getReadUnmappedFlag() || r.isSecondaryOrSupplementary() {
                    continue;
                }
                let read=r.tryGetReadName()?.ok_or_else(||SAMRecordError::NullPointer(
                    "Cannot invoke \"String.equals(Object)\" because the return value of \"htsjdk.samtools.SAMRecord.getReadName()\" is null".into()))?;
                if n > 1 && Some(read) != name.as_deref() {
                    r.setDuplicateReadFlag(true);
                }
            }
            self.records[0].setDuplicateReadFlag(false);
        }
        if !self.records[0].equals(&self.records[representative])? {
            return Err(SAMAttributeError::Sam(format!("BUG: the representative was not the first record after sorting.\nFIRST: {}\nSECOND: {}",
                self.records[0].getSAMString()?,self.records[representative].getSAMString()?)).into());
        }
        self.needs_sorting = false;
        Ok(())
    }
    pub fn getRecords(&mut self) -> SetResult<&[SAMRecord]> {
        self.getRecordsWithSort(true)
    }
    pub fn getRecordsWithSort(&mut self, sort: bool) -> SetResult<&[SAMRecord]> {
        if sort && self.needs_sorting {
            self.sort()?;
        }
        Ok(&self.records)
    }
    /// Consume the set after the same sorting and flag updates as getRecords.
    pub fn intoRecords(mut self) -> SetResult<Vec<SAMRecord>> {
        self.getRecords()?;
        Ok(self.records)
    }
    pub fn getRecordsMut(&mut self, sort: bool) -> SetResult<&mut [SAMRecord]> {
        if sort && self.needs_sorting {
            self.sort()?;
        }
        Ok(&mut self.records)
    }
    pub fn getRepresentative(&self) -> Option<&SAMRecord> {
        self.representative.map(|i| &self.records[i])
    }
    pub fn size(&self) -> i32 {
        self.records.len() as i32
    }
    pub fn numDuplicates(&self) -> i32 {
        self.records
            .iter()
            .filter(|r| !r.getReadUnmappedFlag() && !r.isSecondaryOrSupplementary())
            .count() as i32
    }
    pub fn isEmpty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn setDuplicateFlag(&mut self, set: bool) {
        self.set_duplicate_flag = set;
    }
}

// Fallible merge sort. Returning Equal on a comparator error would violate
// the ordering contract of slice::sort_by.
fn stable_order(
    records: &[SAMRecord],
    comparator: &SAMRecordDuplicateComparator,
    order: &mut [usize],
    scratch: &mut [usize],
) -> SetResult<()> {
    if order.len() < 2 {
        return Ok(());
    }
    let mid = order.len() / 2;
    let (left, right) = order.split_at_mut(mid);
    let (workspace_a, workspace_b) = scratch.split_at_mut(mid);
    stable_order(records, comparator, left, workspace_a)?;
    stable_order(records, comparator, right, workspace_b)?;
    let (mut i, mut j) = (0, 0);
    for slot in scratch.iter_mut() {
        if j == right.len()
            || (i < left.len() && comparator.compare(&records[left[i]], &records[right[j]])? <= 0)
        {
            *slot = left[i];
            i += 1;
        } else {
            *slot = right[j];
            j += 1;
        }
    }
    order.copy_from_slice(scratch);
    Ok(())
}
