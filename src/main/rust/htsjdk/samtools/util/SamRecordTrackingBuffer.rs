/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! Hold consecutive SAM records while their results arrive out of order.
//! Each block can spill to a private BAM-record stream. A clone of the result
//! callback replaces the Java subclass instantiated for each emitted ordinal.
#![allow(non_snake_case)]

use super::{
    super::{BAMRecordCodec, SAMFileHeader, SAMRecord},
    DiskBackedQueue, SamRecordWithOrdinal,
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
};

struct Block {
    records: DiskBackedQueue<SAMRecord, BAMRecordCodec<'static>>,
    limit: i32,
    original: i64,
    current: i64,
    end: i64,
    // A missing cell means the record has not been examined yet.
    results: Vec<Option<bool>>,
}
impl Block {
    fn can_add(&self) -> bool {
        self.end.wrapping_sub(self.original).wrapping_add(1) < i64::from(self.limit)
            && self.records.canAdd()
    }
    fn drained(&self) -> bool {
        let last = if self.can_add() {
            self.original.wrapping_add(i64::from(self.limit))
        } else {
            self.end
        };
        self.current > last
    }
    fn index(&self, ordinal: i64) -> Result<usize, String> {
        let value = ordinal.wrapping_sub(self.original);
        let index =
            i32::try_from(value).map_err(|_| format!("Error: index out of range: {value}"))?;
        usize::try_from(index).map_err(|_| format!("bitIndex < 0: {index}"))
    }
    fn result(&self) -> Result<Option<bool>, String> {
        Ok(self
            .results
            .get(self.index(self.current)?)
            .copied()
            .flatten())
    }
    fn add(&mut self, record: SAMRecord, ordinal: i64) -> Result<(), String> {
        if self.records.isEmpty() {
            self.current = ordinal;
            self.end = ordinal.wrapping_sub(1);
        }
        self.records.add(record).map_err(|e| e.to_string())?;
        self.end = self.end.wrapping_add(1);
        Ok(())
    }
    fn contains(&self, ordinal: i64) -> bool {
        self.current <= ordinal && ordinal <= self.end
    }
}

pub struct SamRecordTrackingBuffer<F> {
    available: i32,
    block_size: i32,
    directories: Vec<PathBuf>,
    header: Option<Arc<SAMFileHeader>>,
    head: i64,
    tail: i64,
    blocks: VecDeque<Block>,
    apply: F,
}

impl<F: FnMut(Option<&mut SAMRecord>, i64, bool) + Clone> SamRecordTrackingBuffer<F> {
    pub fn new<P: AsRef<Path>>(
        max_records_in_ram: i32,
        block_size: i32,
        temporary_dirs: impl IntoIterator<Item = P>,
        header: impl Into<Option<Arc<SAMFileHeader>>>,
        apply: F,
    ) -> Self {
        Self {
            available: max_records_in_ram,
            block_size,
            directories: temporary_dirs
                .into_iter()
                .map(|p| p.as_ref().to_owned())
                .collect(),
            header: header.into(),
            head: -1,
            tail: -1,
            blocks: VecDeque::new(),
            apply,
        }
    }
    pub fn isEmpty(&self) -> bool {
        self.blocks.front().is_none_or(|b| b.records.isEmpty())
    }
    pub fn canEmit(&self) -> Result<bool, String> {
        match self.blocks.front() {
            Some(first) => Ok(first.result()?.is_some()),
            None => Ok(false),
        }
    }

    pub fn add<G: FnMut(Option<&mut SAMRecord>, i64, bool)>(
        &mut self,
        item: &SamRecordWithOrdinal<G>,
    ) -> Result<(), String> {
        let record = item.getRecord().ok_or("null SAM record")?;
        self.addRecord(record.clone(), item.getRecordOrdinal())
    }

    /// Move the alignment directly into the queue when the caller has no
    /// further use for its copy. Only the ordinal is needed for results.
    pub fn addRecord(&mut self, record: SAMRecord, ordinal: i64) -> Result<(), String> {
        if self.isEmpty() {
            self.head = ordinal;
            self.tail = ordinal.wrapping_sub(1);
        }
        self.tail = self.tail.wrapping_add(1);
        if ordinal != self.tail {
            return Err("The records were added out of order".into());
        }
        if self.blocks.back().is_none_or(|b| !b.can_add()) {
            let capacity = self.block_size.min(self.available);
            self.available = self.available.wrapping_sub(capacity);
            let records = DiskBackedQueue::newInstance(
                BAMRecordCodec::new(self.header.clone()),
                capacity,
                &self.directories,
            )
            .map_err(|e| e.to_string())?;
            self.blocks.push_back(Block {
                records,
                limit: self.block_size,
                original: ordinal,
                current: 0,
                end: -1,
                results: Vec::new(),
            });
        }
        self.blocks
            .back_mut()
            .expect("a new block was installed")
            .add(record, ordinal)
    }

    /// Java next() distinguishes an empty queue from a record pending review.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<SamRecordWithOrdinal<F>, String> {
        let first = self
            .blocks
            .front_mut()
            .filter(|b| !b.records.isEmpty())
            .ok_or("Attempting to remove an element from an empty SamRecordTrackingBuffer")?;
        let examined=first.result()?.ok_or("Attempting to get a samRecordWithOrdinal from the SamRecordTrackingBuffer that has not been through marked as examined. canEmit() must return true in order to call next()")?;
        if !first.records.headRecordIsFromDisk() {
            self.available = self.available.wrapping_add(1);
        }
        let record = first.records.poll().map_err(|e| e.to_string())?;
        let mut item = SamRecordWithOrdinal::withRecord(record, first.current, self.apply.clone());
        item.setResultState(examined);
        first.current = first.current.wrapping_add(1);
        if first.drained() {
            self.blocks.pop_front();
        }
        self.head = self.head.wrapping_add(1);
        Ok(item)
    }
    pub fn remove(&mut self) -> Result<(), String> {
        self.next().map(drop)
    }

    /// Preserve HTSJDK's inclusive ordinal arithmetic even before the first
    /// insertion and after explicitly closing the queue.
    pub fn size(&self) -> i64 {
        self.tail.wrapping_sub(self.head).wrapping_add(1)
    }
    pub fn contains<G: FnMut(Option<&mut SAMRecord>, i64, bool)>(
        &self,
        item: &SamRecordWithOrdinal<G>,
    ) -> bool {
        self.containsOrdinal(item.getRecordOrdinal())
    }
    pub(crate) fn containsOrdinal(&self, ordinal: i64) -> bool {
        self.blocks.iter().any(|block| block.contains(ordinal))
    }
    pub fn setResultState<G: FnMut(Option<&mut SAMRecord>, i64, bool)>(
        &mut self,
        item: &SamRecordWithOrdinal<G>,
        state: bool,
    ) -> Result<(), String> {
        self.setResultStateByOrdinal(item.getRecordOrdinal(), state)
    }
    pub fn setResultStateByOrdinal(&mut self, ordinal: i64, state: bool) -> Result<(), String> {
        let block=self.blocks.iter_mut().find(|b|b.contains(ordinal)).ok_or_else(||format!("Attempted to set examined information on a samRecordWithOrdinal whose index is not found in the SamRecordTrackingBuffer. recordIndex: {ordinal}"))?;
        let index = block.index(ordinal)?;
        if index >= block.results.len() {
            block.results.resize(index + 1, None);
        }
        block.results[index] = Some(state);
        Ok(())
    }

    pub fn close(&mut self) {
        self.blocks.clear();
    }
}
