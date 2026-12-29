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
//! For unsorted input Java compares identity hash codes, which vary by JVM.
//! Here all records have the same key, as on a JVM whose hash codes are
//! constant (-XX:hashCode=2 on HotSpot). The queue alone then decides: two
//! inputs alternate, and more inputs interleave in a fixed pattern. Supply
//! withIdentityHash for other keys. Neither order is a sorting promise.
#![allow(non_snake_case)]

use super::{
    util::{CloseableIterator, IteratorError},
    SAMFileHeader, SAMRecord, SAMRecordComparator, SAMRecordError, SAMRecordQueryNameComparator,
    SAMTagValue, SamFileHeaderMerger, SamMergeError, SamReadIterator, SamReader, SamReaderError,
    SortOrder,
};
use java_behavior::priority_queue::{JavaComparator, JavaPriorityQueue};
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

/// The inputs, and their order by the next record of each. The queue holds
/// positions in `sources`. An input enters it only after receiving a record.
struct Inputs<'a> {
    merger: SamFileHeaderMerger,
    order: SortOrder,
    compare: Option<Box<dyn SAMRecordComparator + Send + Sync>>,
    sources: Vec<Source<'a>>,
}

/// Only for a caller who goes on after a failed comparison: an input can then
/// be in the queue twice and run out of records there.
fn no_record() -> SAMRecordError {
    SAMRecordError::NullPointer("An input of the merge has no next record".into())
}

impl JavaComparator<usize> for Inputs<'_> {
    type Error = SamMergeError;
    fn compare(&mut self, left: &usize, right: &usize) -> Result<i32> {
        self.compare_sources(*left, *right)
    }
}
impl Inputs<'_> {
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
            return Ok(l.key.wrapping_sub(r.key));
        }
        let a = l.next.as_ref().ok_or_else(no_record)?;
        let b = r.next.as_ref().ok_or_else(no_record)?;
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
}

pub struct MergingSamRecordIterator<'a> {
    queue: JavaPriorityQueue<usize, Inputs<'a>>,
    identity: Option<HashKey<'a>>,
    pending: Vec<(Option<usize>, Start<'a>)>,
    failure: Option<SamMergeError>,
}
impl<'a> MergingSamRecordIterator<'a> {
    fn empty<R>(merger: &SamFileHeaderMerger<R>) -> Self {
        let order = merger.getMergedHeader().getSortOrder();
        let mut queue = JavaPriorityQueue::new(Inputs {
            merger: merger.header_view(),
            order,
            compare: order.getComparatorInstance(),
            sources: Vec::new(),
        });
        // A failed comparison can leave a position in the queue twice.
        queue.resolve(|&index| index, None);
        Self {
            queue,
            identity: None,
            pending: Vec::new(),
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
        Self::from_iterators(merger, iterators, assume_sorted, None)
    }
    /// Identity keys are evaluated once per record, using zero-based input
    /// and record ordinals. They are ignored for every sorted order.
    pub fn withIdentityHash(
        merger: &'a SamFileHeaderMerger,
        iterators: impl IntoIterator<Item = (Arc<SAMFileHeader>, SamReadIterator<'a>)>,
        assume_sorted: bool,
        key: impl Fn(usize, u64, &SAMRecord) -> i32 + 'a,
    ) -> Result<Self> {
        Self::from_iterators(merger, iterators, assume_sorted, Some(Box::new(key)))
    }
    fn from_iterators(
        merger: &'a SamFileHeaderMerger,
        iterators: impl IntoIterator<Item = (Arc<SAMFileHeader>, SamReadIterator<'a>)>,
        assume_sorted: bool,
        identity: Option<HashKey<'a>>,
    ) -> Result<Self> {
        let mut result = Self::empty(merger);
        result.identity = identity;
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
        Self::from_header_merger(merger, assume_sorted, None)
    }
    pub fn fromHeaderMergerWithIdentityHash<R: 'a>(
        merger: &'a mut SamFileHeaderMerger<R>,
        assume_sorted: bool,
        key: impl Fn(usize, u64, &SAMRecord) -> i32 + 'a,
    ) -> Result<Self> {
        Self::from_header_merger(merger, assume_sorted, Some(Box::new(key)))
    }
    fn from_header_merger<R: 'a>(
        merger: &'a mut SamFileHeaderMerger<R>,
        assume_sorted: bool,
        identity: Option<HashKey<'a>>,
    ) -> Result<Self> {
        let mut result = Self::empty(merger);
        result.identity = identity;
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
    fn check(&self, header: &SAMFileHeader, assume_sorted: bool) -> Result<Option<usize>> {
        // Membership uses LinkedHashSet equality. Subsequent group
        // translations use IdentityHashMap and require an actual source.
        let Inputs { merger, order, .. } = self.queue.comparator();
        let index = merger.input_index(header);
        if index.is_none() && merger.find_equivalent(header).is_none() {
            return Err(SamMergeError::Sam(
                "All iterators to be merged must be accounted for in the SAM header merger".into(),
            ));
        }
        if !assume_sorted && *order != SortOrder::unsorted && *order != header.getSortOrder() {
            return Err(SamMergeError::Sam(
                "Files are not compatible with sort order".to_owned(),
            ));
        }
        Ok(index)
    }
    pub fn getMergedHeader(&self) -> &SAMFileHeader {
        self.queue.comparator().merger.getMergedHeader()
    }
    fn initialize(&mut self) -> Result<()> {
        for (header, start) in std::mem::take(&mut self.pending) {
            let sources = &mut self.queue.comparator_mut().sources;
            let index = sources.len();
            sources.push(Source {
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
        let inputs = self.queue.comparator_mut();
        let source = &mut inputs.sources[index];
        if let Some(record) = source.records.next().transpose()? {
            if let (SortOrder::unsorted, Some(identity)) = (inputs.order, &self.identity) {
                source.key = identity(index, source.ordinal, &record);
            }
            source.ordinal = source.ordinal.wrapping_add(1);
            source.next = Some(record);
            self.queue.offer(index)?;
        } else {
            source.close();
        }
        Ok(())
    }
    fn take_next(&mut self) -> Result<Option<SAMRecord>> {
        let Some(index) = self.queue.poll()? else {
            return Ok(None);
        };
        let source = &mut self.queue.comparator_mut().sources[index];
        let header = source.header;
        let mut record = source.next.take().ok_or_else(no_record)?;
        self.advance(index)?;
        let merger = &self.queue.comparator().merger;
        record.setHeader(merger.sharedHeader())?;
        if merger.hasReadGroupCollisions() {
            translate(&mut record, "RG", |id| {
                merger.translated_read_group(header, id)
            })?;
        }
        if merger.hasProgramGroupCollisions() {
            translate(&mut record, "PG", |id| {
                merger.translated_program(header, id)
            })?;
        }
        Ok(Some(record))
    }
    /// Eagerly surface reader failures during initialization.
    pub fn tryHasNext(&mut self) -> Result<bool> {
        if let Some(error) = self.failure.take() {
            return Err(error);
        }
        self.initialize()?;
        Ok(!self.queue.is_empty())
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
        self.tryHasNext()?;
        self.take_next()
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
    /// Java closes only the iterators in the priority queue, in the order of
    /// its iterator. A close before the first lazy read has no effect.
    /// Existing lookahead remains visible to hasNext after close.
    pub fn close(&mut self) {
        self.close_queued(true);
    }
    fn close_queued(&mut self, again: bool) {
        let queued: Vec<usize> = self.queue.iter().copied().collect();
        let sources = &mut self.queue.comparator_mut().sources;
        for index in queued {
            if again || !sources[index].closed {
                sources[index].close();
            }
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
        self.close_queued(false);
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
