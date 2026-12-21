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

//! Streaming merge of SAM readers or preselected record iterators.
//!
//! One record per nonempty input participates in a fallible priority queue.
//! Coordinate, query-name and duplicate order use HTSJDK's full comparisons.
//! For unsorted input Java uses identityHashCode, which varies by JVM. The
//! native default uses a stable key per source and ordinal instead. Use
//! `preserveInputOrder` for concatenation or `withIdentityHash` for custom keys.
#![allow(non_snake_case)]

use super::{
    util::{CloseableIterator, IteratorError},
    SAMFileHeader, SAMRecord, SAMRecordComparator, SAMRecordError, SAMRecordQueryNameComparator,
    SAMTagValue, SamFileHeaderMerger, SamMergeError, SamReadIterator, SamReader, SamReaderError,
    SortOrder,
};
use std::sync::Arc;

type Result<T> = std::result::Result<T, SamMergeError>;
type Start<'a> = Box<dyn FnOnce() -> Result<SamReadIterator<'a>> + 'a>;
type HashKey<'a> = Box<dyn Fn(usize, u64, &SAMRecord) -> i32 + 'a>;

struct Source<'a> {
    header: Option<usize>,
    records: SamReadIterator<'a>,
    next: Option<SAMRecord>,
    ordinal: u64,
    key: i32,
    closed: bool,
}
impl Source<'_> {
    fn close(&mut self) {
        self.closed = true;
        self.records.close();
    }
}

pub struct MergingSamRecordIterator<'a> {
    merger: SamFileHeaderMerger,
    order: SortOrder,
    compare: Option<Box<dyn SAMRecordComparator + Send + Sync>>,
    // None selects the input index itself, without narrowing it to an i32.
    identity: Option<HashKey<'a>>,
    pending: Vec<(Option<usize>, Start<'a>)>,
    sources: Vec<Source<'a>>,
    heap: Vec<usize>,
    failure: Option<SamMergeError>,
}
impl<'a> MergingSamRecordIterator<'a> {
    fn empty<R>(merger: &SamFileHeaderMerger<R>) -> Self {
        let order = merger.getMergedHeader().getSortOrder();
        Self {
            merger: merger.header_view(),
            order,
            compare: order.getComparatorInstance(),
            identity: Some(Box::new(native_key)),
            pending: Vec::new(),
            sources: Vec::new(),
            heap: Vec::new(),
            failure: None,
        }
    }
    /// Create the merge from explicit header and iterator pairs, in the
    /// caller's iteration order. The first record of each input is read now.
    pub fn new(
        merger: &'a SamFileHeaderMerger,
        iterators: impl IntoIterator<Item = (Arc<SAMFileHeader>, SamReadIterator<'a>)>,
        assume_sorted: bool,
    ) -> Result<Self> {
        Self::withIdentityHash(merger, iterators, assume_sorted, native_key)
    }
    /// Identity keys are evaluated once per record, using zero-based input
    /// and record ordinals. They are ignored for every sorted order.
    pub fn withIdentityHash(
        merger: &'a SamFileHeaderMerger,
        iterators: impl IntoIterator<Item = (Arc<SAMFileHeader>, SamReadIterator<'a>)>,
        assume_sorted: bool,
        key: impl Fn(usize, u64, &SAMRecord) -> i32 + 'a,
    ) -> Result<Self> {
        let mut result = Self::empty(merger);
        result.identity = Some(Box::new(key));
        for (header, records) in iterators {
            let index = result.check(&header, assume_sorted)?;
            result.pending.push((index, Box::new(move || Ok(records))));
        }
        if result.pending.is_empty() {
            return Err(SamMergeError::EmptyInputs);
        }
        result.initialize()?;
        Ok(result)
    }
    /// Reader iterators are opened lazily on the first hasNext or next call.
    pub fn fromReaders<'input, R: SamReader<'input> + 'a>(
        merger: &'a SamFileHeaderMerger,
        readers: &'a mut [R],
        assume_sorted: bool,
    ) -> Result<Self>
    where
        'input: 'a,
    {
        if readers.is_empty() {
            return Err(SamMergeError::EmptyInputs);
        }
        let mut result = Self::empty(merger);
        for reader in readers {
            let header = reader
                .getFileHeader()
                .ok_or_else(|| SamReaderError::illegal_state("File reader is closed"))?;
            let index = result.check(header, assume_sorted)?;
            result
                .pending
                .push((index, Box::new(move || Ok(reader.iterator()?))));
        }
        Ok(result)
    }
    /// Use the live collection transferred to fromOwnedReaders. The
    /// mutable borrow lasts for the iterator's lifetime.
    pub fn fromHeaderMerger<R: 'a>(
        merger: &'a mut SamFileHeaderMerger<R>,
        assume_sorted: bool,
    ) -> Result<Self> {
        Self::fromHeaderMergerWithIdentityHash(merger, assume_sorted, native_key)
    }
    pub fn fromHeaderMergerWithIdentityHash<R: 'a>(
        merger: &'a mut SamFileHeaderMerger<R>,
        assume_sorted: bool,
        key: impl Fn(usize, u64, &SAMRecord) -> i32 + 'a,
    ) -> Result<Self> {
        let mut result = Self::empty(merger);
        result.identity = Some(Box::new(key));
        let set = merger.retained.as_mut().ok_or_else(|| {
            SAMRecordError::NullPointer(
                r#"Cannot invoke "java.util.Collection.size()" because "readers" is null"#.into(),
            )
        })?;
        if set.readers.is_empty() {
            return Err(SamMergeError::EmptyInputs);
        }
        let open = set.open;
        for reader in &mut set.readers {
            let header = (set.header)(reader)
                .ok_or_else(|| SamReaderError::illegal_state("File reader is closed"))?;
            let index = result.check(header, assume_sorted)?;
            result
                .pending
                .push((index, Box::new(move || Ok(open(reader)?))));
        }
        Ok(result)
    }
    /// For an unsorted merge, emit the remaining records in caller-supplied
    /// input order, preserving the order within each input. This overrides any
    /// identity key. Sorted merges continue to use their normal comparator.
    ///
    /// Call before consuming records to give a stable downstream sort the same
    /// tie order as concatenating the inputs. Use the same input order on both
    /// sides of a comparison: an independent Java unsorted merge may interleave
    /// equal-scoring duplicate candidates differently. This does not group or
    /// sort records by name or coordinate.
    #[must_use]
    pub fn preserveInputOrder(mut self) -> Self {
        if self.order == SortOrder::unsorted {
            self.identity = None;
            // Explicit iterators already have a head record in the heap.
            // Sorting its unique source indices also restores the min-heap.
            self.heap.sort_unstable();
        }
        self
    }
    fn check(&self, header: &SAMFileHeader, assume_sorted: bool) -> Result<Option<usize>> {
        // Membership uses LinkedHashSet equality. Subsequent group
        // translations use IdentityHashMap and require an actual source.
        let index = self.merger.input_index(header);
        if index.is_none() && self.merger.find_equivalent(header).is_none() {
            return Err(SamMergeError::Sam(
                "All iterators to be merged must be accounted for in the SAM header merger".into(),
            ));
        }
        if !assume_sorted
            && self.order != SortOrder::unsorted
            && self.order != header.getSortOrder()
        {
            return Err(SamMergeError::Sam(
                "Files are not compatible with sort order".to_owned(),
            ));
        }
        Ok(index)
    }
    pub fn getMergedHeader(&self) -> &SAMFileHeader {
        self.merger.getMergedHeader()
    }
    fn initialize(&mut self) -> Result<()> {
        for (header, start) in std::mem::take(&mut self.pending) {
            let index = self.sources.len();
            self.sources.push(Source {
                header,
                records: start()?,
                next: None,
                ordinal: 0,
                key: 0,
                closed: false,
            });
            self.advance(index)?;
        }
        Ok(())
    }
    fn advance(&mut self, index: usize) -> Result<()> {
        let source = &mut self.sources[index];
        if let Some(record) = source.records.next().transpose()? {
            if self.order == SortOrder::unsorted {
                if let Some(key) = &self.identity {
                    source.key = key(index, source.ordinal, &record);
                }
            }
            source.ordinal = source.ordinal.wrapping_add(1);
            source.next = Some(record);
            self.offer(index)?;
        } else {
            source.close();
        }
        Ok(())
    }
    fn merged_reference(&self, record: &SAMRecord) -> Result<i32> {
        let mut reference = record.getReferenceIndex()?;
        if reference == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            reference = record.getMateReferenceIndex()?;
        }
        if reference == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            return Ok(reference);
        }
        let header = record.getHeader().ok_or_else(|| {
            SamMergeError::Sam("No sequence dictionary mapping available for header: null".into())
        })?;
        self.merger.getMergedSequenceIndex(header, reference)
    }
    fn compare_sources(&self, left: usize, right: usize) -> Result<i32> {
        let l = &self.sources[left];
        let r = &self.sources[right];
        if self.order == SortOrder::unsorted {
            return Ok(if self.identity.is_some() {
                l.key.wrapping_sub(r.key)
            } else {
                left.cmp(&right) as i32
            });
        }
        // An input enters the heap only after receiving a record.
        let a = l.next.as_ref().expect("queued record");
        let b = r.next.as_ref().expect("queued record");
        if self.order == SortOrder::coordinate && self.merger.hasMergedSequenceDictionary() {
            let first = self.merged_reference(a)?;
            let second = self.merged_reference(b)?;
            let coordinate = match (first, second) {
                (-1, -1) => 0,
                (-1, _) => 1,
                (_, -1) => -1,
                (i, j) if i != j => i.wrapping_sub(j),
                _ => a.getAlignmentStart().wrapping_sub(b.getAlignmentStart()),
            };
            return if coordinate != 0 {
                Ok(coordinate)
            } else {
                coordinate_tie(a, b)
            };
        }
        let cmp = self.compare.as_ref().ok_or_else(|| {
            SAMRecordError::NullPointer(
                "Cannot invoke \"Object.getClass()\" because \"this.comparator\" is null"
                    .to_owned(),
            )
        })?;
        Ok(cmp.compare(a, b)?)
    }
    fn offer(&mut self, index: usize) -> Result<()> {
        let mut i = self.heap.len();
        self.heap.push(index);
        while i > 0 {
            let parent = (i - 1) / 2;
            if self.compare_sources(index, self.heap[parent])? >= 0 {
                break;
            }
            self.heap.swap(i, parent);
            i = parent;
        }
        Ok(())
    }
    fn poll(&mut self) -> Result<usize> {
        let index = self.heap.swap_remove(0);
        let mut i = 0;
        // PriorityQueue chooses the left child on equal keys. Preserve the
        // operand order as well for stateful duplicate comparators.
        while i < self.heap.len() / 2 {
            let mut child = 2 * i + 1;
            if child + 1 < self.heap.len()
                && self.compare_sources(self.heap[child], self.heap[child + 1])? > 0
            {
                child += 1;
            }
            if self.compare_sources(self.heap[i], self.heap[child])? <= 0 {
                break;
            }
            self.heap.swap(i, child);
            i = child;
        }
        Ok(index)
    }
    fn take_next(&mut self) -> Result<SAMRecord> {
        let index = self.poll()?;
        let source = &mut self.sources[index];
        let header = source.header;
        let mut record = source.next.take().expect("queued record");
        self.advance(index)?;
        record.setHeader(self.merger.sharedHeader())?;
        if self.merger.hasReadGroupCollisions() {
            translate(&mut record, "RG", |id| {
                self.merger.translated_read_group(header, id)
            })?;
        }
        if self.merger.hasProgramGroupCollisions() {
            translate(&mut record, "PG", |id| {
                self.merger.translated_program(header, id)
            })?;
        }
        Ok(record)
    }
    /// Eagerly surface reader failures during initialization.
    pub fn tryHasNext(&mut self) -> Result<bool> {
        if let Some(error) = self.failure.take() {
            return Err(error);
        }
        self.initialize()?;
        Ok(!self.heap.is_empty())
    }
    /// An initialization failure is delivered by the next iterator item.
    pub fn hasNext(&mut self) -> bool {
        if self.failure.is_some() {
            return true;
        }
        match self.tryHasNext() {
            Ok(more) => more,
            Err(e) => {
                self.failure = Some(e);
                true
            }
        }
    }
    pub fn nextRecord(&mut self) -> Result<Option<SAMRecord>> {
        if self.tryHasNext()? {
            self.take_next().map(Some)
        } else {
            Ok(None)
        }
    }
    /// Java next() dereferences a null queue entry at exhaustion. The
    /// ordinary Rust Iterator and nextRecord retain their Option contracts.
    pub fn nextOrError(&mut self) -> Result<SAMRecord> {
        self.nextRecord()?.ok_or_else(|| {
            SAMRecordError::NullPointer(
                r#"Cannot invoke "htsjdk.samtools.ComparableSamRecordIterator.next()" because "iterator" is null"#.into(),
            ).into()
        })
    }
    pub fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "MergingSAMRecorderIterator.remove()",
        )))
    }
    /// Java closes only the iterators in the priority queue, in heap order.
    /// A close before the first lazy read has no effect. Existing lookahead
    /// remains visible to hasNext after close.
    pub fn close(&mut self) {
        for &index in &self.heap {
            self.sources[index].close();
        }
    }
}
impl Iterator for MergingSamRecordIterator<'_> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        self.nextRecord().transpose()
    }
}
impl CloseableIterator for MergingSamRecordIterator<'_> {
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn close(&mut self) {
        Self::close(self)
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Self::remove(self)
    }
}
impl Drop for MergingSamRecordIterator<'_> {
    fn drop(&mut self) {
        for &index in &self.heap {
            if !self.sources[index].closed {
                self.sources[index].close();
            }
        }
    }
}

/// Keep the raw mate index as the final tie breaker, as the merged dictionary
/// comparator overrides only fileOrderCompare in the original implementation.
fn coordinate_tie(a: &SAMRecord, b: &SAMRecord) -> Result<i32> {
    let strand = a
        .getReadNegativeStrandFlag()
        .cmp(&b.getReadNegativeStrandFlag());
    if !strand.is_eq() {
        return Ok(strand as i32);
    }
    let name = SAMRecordQueryNameComparator.fileOrderCompare(a, b)?;
    if name != 0 {
        return Ok(name);
    }
    let flags = a
        .getFlags()
        .cmp(&b.getFlags())
        .then(a.getMappingQuality().cmp(&b.getMappingQuality()));
    if !flags.is_eq() {
        return Ok(flags as i32);
    }
    Ok(a.getMateReferenceIndex()?
        .cmp(&b.getMateReferenceIndex()?)
        .then(a.getMateAlignmentStart().cmp(&b.getMateAlignmentStart()))
        .then(a.getInferredInsertSize().cmp(&b.getInferredInsertSize())) as i32)
}

fn translate<'a>(
    record: &mut SAMRecord,
    tag: &str,
    map: impl FnOnce(&str) -> Result<Option<&'a str>>,
) -> Result<()> {
    let Some(value) = record.getAttribute(tag)? else {
        return Ok(());
    };
    let SAMTagValue::String(original) = value else {
        let class = value.className();
        return Err(SAMRecordError::ClassCast(format!("class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')")).into());
    };
    let assigned = map(original)?.map(|s| SAMTagValue::String(s.to_owned()));
    record.setAttribute(tag, assigned)?;
    Ok(())
}

fn native_key(source: usize, ordinal: u64, _record: &SAMRecord) -> i32 {
    let mut value = ((source as u64) << 32) ^ ordinal;
    value = value.wrapping_add(0x9e3779b97f4a7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((value ^ (value >> 31)) & 0x7fff_ffff) as i32
}
