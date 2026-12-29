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

//! Shared coordinate-ordered traversal for per-base pileups and block edges.
//! Input is consumed lazily. Empty positions in a skipped region occupy next to
//! no storage, even for long reference skips in RNA alignments.
#![allow(non_snake_case, private_bounds)]

use super::super::{
    filter::{
        AggregateFilter, DuplicateReadFilter, FilteringIteratorError, FilteringSamIterator,
        SamRecordFilter, SecondaryOrSupplementaryFilter,
    },
    Cigar, CigarOperator, SAMAttributeError, SAMFileHeader, SAMRecord, SAMRecordError,
    SAMSequenceRecord, SamReadIterator, SamReader, SamReaderError, SortOrder,
};
use super::{
    locus_slots::LocusSlots, CloseableIterator, Interval, IntervalList,
    IntervalListReferenceSequenceMask, IteratorError, Locus, LocusComparator, LocusImpl, Log,
    OverlapDetector, ReferenceSequenceMask, SamRecordIntervalIteratorFactory,
    SequenceListsDifferException, SequenceUtil, WholeGenomeReferenceSequenceMask,
};
use std::{error::Error, fmt, sync::Arc};

#[derive(Debug)]
pub enum LocusIteratorError {
    Record(SAMRecordError),
    Input(FilteringIteratorError),
    Dictionaries(SequenceListsDifferException),
    Index(String),
    /// Java's list of loci cannot become this long.
    Memory,
}
type Failure = LocusIteratorError;
pub(super) type LocusResult<T> = Result<T, Failure>;
impl LocusIteratorError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Record(e) => e.className(),
            Self::Input(e) => e.className(),
            Self::Dictionaries(e) => e.getClassName(),
            Self::Index(_) => "java.lang.IndexOutOfBoundsException",
            Self::Memory => "java.lang.OutOfMemoryError",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Input(e) => e.getMessage(),
            Self::Dictionaries(e) => e.getMessage().map(str::to_owned),
            Self::Index(s) => Some(s.clone()),
            Self::Memory => Some("Java heap space".into()),
        }
    }
    fn sam(message: impl Into<String>) -> Self {
        Self::Record(SAMAttributeError::Sam(message.into()).into())
    }
    fn state(message: impl Into<String>) -> Self {
        Self::Record(SAMRecordError::IllegalState(message.into()))
    }
    fn unsupported(message: impl Into<String>) -> Self {
        Self::Record(SAMRecordError::UnsupportedOperation(message.into()))
    }
    fn mask(message: String) -> Self {
        if message.starts_with("Cannot look at an earlier sequence") {
            Self::Record(SAMRecordError::IllegalArgument(message))
        } else {
            Self::Index(message)
        }
    }
}
impl From<SAMRecordError> for Failure {
    fn from(e: SAMRecordError) -> Self {
        Self::Record(e)
    }
}
impl From<FilteringIteratorError> for Failure {
    fn from(e: FilteringIteratorError) -> Self {
        Self::Input(e)
    }
}
impl From<SamReaderError> for Failure {
    fn from(e: SamReaderError) -> Self {
        Self::Input(e.into())
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .as_deref()
                .unwrap_or_else(|| self.className()),
        )
    }
}
impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Record(e) => Some(e),
            Self::Input(e) => Some(e),
            Self::Dictionaries(e) => Some(e),
            Self::Index(_) | Self::Memory => None,
        }
    }
}

// The two implementations correspond to the package-private abstract
// accumulation methods. Both use the same mask, thresholds and lookahead.
pub(super) trait LocusModel: Locus + Sized {
    const NAME: &'static str;
    const EDGE: bool;
    /// Whether insertions and deletions can be accumulated.
    const INDELS: bool;
    /// State of the accumulation which belongs to no single locus.
    type Shared;
    fn new_locus(sequence: Arc<SAMSequenceRecord>, position: i32) -> Self;
    /// Forget the reads of a used locus, but keep the storage.
    fn clear(&mut self);
    /// Move a cleared locus. It then equals a new one.
    fn move_to(&mut self, sequence: &Arc<SAMSequenceRecord>, position: i32);
    fn matching_depth(&self) -> i32;
    fn accumulate(
        span: &mut Accumulation<Self>,
        targets: &mut Targets,
        shared: &mut Self::Shared,
        reference: &Arc<SAMSequenceRecord>,
        record: &Arc<SAMRecord>,
        quality: i32,
        indels: bool,
    ) -> LocusResult<()>;
}

pub(super) struct Targets {
    pub(super) header: SAMFileHeader,
    pub(super) intervals: Option<Vec<Interval>>,
    pub(super) detector: Option<OverlapDetector<Interval>>,
    pub(super) cursor: usize,
}

// Equivalence: EQH-LOCUS-PAGES
// The logical accumulator has a slot for every reference position in
// [first,last]. Only non-empty slots are materialized, all of them inside this range.
pub(super) struct Accumulation<K> {
    reference: Option<Arc<SAMSequenceRecord>>,
    /// The first and the last position. They go on behind the largest `i32`, where the
    /// positions of Java's loci wrap around. `as i32` is Java's position.
    first: i64,
    last: i64,
    entries: LocusSlots<K>,
    /// Cleared loci whose storage serves again.
    free: Vec<K>,
}
impl<K: LocusModel> Accumulation<K> {
    fn new() -> Self {
        Self {
            reference: None,
            first: 0,
            last: 0,
            entries: LocusSlots::new(),
            free: Vec::new(),
        }
    }
    pub(super) fn first(&self) -> Option<i32> {
        self.reference.as_ref().map(|_| self.first as i32)
    }
    fn front(&self) -> Option<LocusImpl> {
        self.reference
            .as_ref()
            .map(|r| LocusImpl::new(r.getSequenceIndex(), self.first as i32))
    }
    pub(super) fn extend(
        &mut self,
        reference: &Arc<SAMSequenceRecord>,
        first: i32,
        last: i32,
        prepend: bool,
    ) -> LocusResult<()> {
        let length = last.wrapping_sub(first);
        if self.reference.is_none() {
            if length >= 0 {
                self.reference = Some(Arc::clone(reference));
                self.first = i64::from(first);
                self.last = self.first + i64::from(length);
            }
            return Ok(());
        }
        if prepend {
            self.first -= 1;
        }
        // Java's newLocusesCount, which is one less than the number of new loci
        let index = first.wrapping_sub(self.first as i32);
        let more = index.wrapping_add(length).wrapping_sub(self.size());
        if more >= 0 {
            if more >= i32::MAX - self.size() {
                return Err(Failure::Memory);
            }
            self.last += i64::from(more) + 1;
        }
        Ok(())
    }
    /// The loop of EdgeReadIterator, which adds loci up to and including `end`
    pub(super) fn extend_to(
        &mut self,
        reference: &Arc<SAMSequenceRecord>,
        first: i32,
        end: i32,
    ) -> LocusResult<()> {
        self.reference.get_or_insert_with(|| {
            (self.first, self.last) = (first.into(), first.into());
            Arc::clone(reference)
        });
        let next = (self.last as i32).wrapping_add(1);
        if next <= end {
            let last = self.last + i64::from(end) - i64::from(next) + 1;
            // No position lies behind the largest one, so that Java's loop does not end.
            if end == i32::MAX || last - self.first >= i64::from(i32::MAX) {
                return Err(Failure::Memory);
            }
            self.last = last;
        }
        Ok(())
    }
    /// The number of slots from the first to the last position.
    fn size(&self) -> i32 {
        if self.reference.is_none() {
            0
        } else {
            (self.last - self.first + 1) as i32
        }
    }
    /// Where the loci at `length` positions from this one on are, if all of them have a slot
    fn slots_at(&self, position: i32, length: i32) -> Option<i64> {
        let index = position.wrapping_sub(self.first as i32);
        let size = self.size();
        (index >= 0 && index < size && length <= size - index)
            .then_some(self.first + i64::from(index))
    }
    pub(super) fn at(&mut self, position: i32) -> LocusResult<&mut K> {
        let (Some(reference), Some(place)) = (&self.reference, self.slots_at(position, 1)) else {
            let origin = self.first().unwrap_or(position);
            return Err(Failure::Index(format!(
                "Index {} out of bounds for length {}",
                position.wrapping_sub(origin),
                self.size()
            )));
        };
        let slots = self.entries.slots(place).ok_or(Failure::Memory)?;
        Ok(slots[0].get_or_insert_with(|| new_or_used(self.free.pop(), reference, position)))
    }
    /// Call `add` with the loci at `length` positions and their distance from `position`, but pass
    /// over the distances that `wanted` refuses.
    /// The result is false, and nothing was done, if some position has no slot.
    #[inline]
    pub(super) fn for_each(
        &mut self,
        position: i32,
        length: i32,
        wanted: impl Fn(i32) -> bool,
        mut add: impl FnMut(&mut K, i32),
    ) -> LocusResult<bool> {
        let (Some(reference), Some(place)) = (&self.reference, self.slots_at(position, length))
        else {
            return Ok(false);
        };
        let mut done = 0;
        while done < length {
            let place = place + i64::from(done);
            let slots = self.entries.slots(place).ok_or(Failure::Memory)?;
            for slot in slots.iter_mut().take((length - done) as usize) {
                if wanted(done) {
                    let locus = slot.get_or_insert_with(|| {
                        new_or_used(self.free.pop(), reference, position.wrapping_add(done))
                    });
                    add(locus, done);
                }
                done += 1;
            }
        }
        Ok(true)
    }
    fn recycle(&mut self, used: Option<K>) {
        if let Some(mut locus) = used {
            locus.clear();
            self.free.push(locus);
        }
    }
    fn remove_skipped(&mut self, stop: LocusImpl) {
        let Some(start) = self.front() else {
            return;
        };
        let order = LocusComparator::new().compare(&start, &stop);
        if order >= 0 {
            return;
        }
        // The next locus with reads, but at most the stop if it is on this sequence.
        let same = start.getSequenceIndex() == stop.getSequenceIndex();
        let stop = self.first - i64::from(order);
        let next = if same && stop <= self.last {
            Some(self.entries.next_occupied(self.first, stop).unwrap_or(stop))
        } else {
            self.entries.next_occupied(self.first, self.last)
        };
        match next {
            Some(next) => {
                self.first = next;
                self.entries.forget_before(next);
            }
            None => self.finish(),
        }
    }
    fn finish(&mut self) {
        self.reference = None;
        self.entries.clear();
    }
    fn pop(&mut self) -> Option<K> {
        let item = self.entries.take(self.first);
        if self.first == self.last {
            self.finish();
        } else {
            self.first += 1;
            self.entries.forget_before(self.first);
        }
        item
    }
    fn front_entry(&self) -> Option<&K> {
        self.entries.get(self.first)
    }
    fn at_limit(&self, limit: i32) -> bool {
        self.reference.is_some() && self.front_entry().map_or(0, |k| k.matching_depth()) >= limit
    }
}

fn new_or_used<K: LocusModel>(
    used: Option<K>,
    reference: &Arc<SAMSequenceRecord>,
    position: i32,
) -> K {
    match used {
        Some(mut locus) => {
            locus.move_to(reference, position);
            locus
        }
        None => K::new_locus(Arc::clone(reference), position),
    }
}

pub(super) fn starts_with_insertion(cigar: &Cigar) -> bool {
    for element in cigar.getCigarElements() {
        let op = element.getOperator();
        if op == CigarOperator::I {
            return true;
        }
        if op.consumesReferenceBases() {
            break;
        }
    }
    false
}

enum Input<'a> {
    Plain(Box<SamReadIterator<'a>>),
    Filtered(Box<FilteringSamIterator<SamReadIterator<'a>, AggregateFilter<'a>>>),
}
impl Input<'_> {
    fn pull(&mut self) -> LocusResult<Option<Arc<SAMRecord>>> {
        let record = match self {
            Self::Plain(s) => s.next().transpose()?,
            Self::Filtered(s) => s.next().transpose()?,
        };
        Ok(record.map(Arc::new))
    }
    fn close(&mut self) {
        match self {
            Self::Plain(s) => s.close(),
            Self::Filtered(s) => s.close(),
        }
    }
}

/// What became of the next record.
enum Placed {
    /// A locus before it comes first.
    Later,
    /// The record was accumulated or passed over.
    Done,
    /// The records from here on have no position.
    NoReference,
}

/// Stateful traversal shared by SamLocusIterator and EdgeReadIterator.
/// The reader is borrowed exclusively and the optional interval list is
/// borrowed for the same traversal. Returned loci own their shared records.
pub struct AbstractLocusIterator<'a, 'input, K: LocusModel> {
    reader: Option<&'a mut dyn SamReader<'input>>,
    source: Option<Input<'a>>,
    filters: Option<Vec<Box<dyn SamRecordFilter + 'a>>>,
    targets: Targets,
    pub(super) shared: K::Shared,
    mask: Option<IntervalListReferenceSequenceMask<'a>>,
    use_index: bool,
    reference: Option<Arc<SAMSequenceRecord>>,
    peek: Option<Arc<SAMRecord>>,
    /// The position of `peek` once it is known that the loci before it come first.
    stop: Option<LocusImpl>,
    accumulator: Accumulation<K>,
    /// The locus to be returned next, or the one that is lent.
    current: Option<K>,
    lent: bool,
    deferred_error: Option<Failure>,
    quality: i32,
    mapping_quality: i32,
    include_non_pf: bool,
    emit_uncovered: bool,
    max_reads: i32,
    warned: bool,
    indels: bool,
    last_reference: i32,
    last_position: i32,
    finished: bool,
}

impl<'a, 'input, K: LocusModel> AbstractLocusIterator<'a, 'input, K> {
    pub fn new(reader: &'a mut dyn SamReader<'input>) -> LocusResult<Self>
    where
        K::Shared: Default,
    {
        let use_index = reader.hasIndex();
        Self::withOptions(reader, None, use_index)
    }
    pub fn withIntervals(
        reader: &'a mut dyn SamReader<'input>,
        list: &'a IntervalList,
    ) -> LocusResult<Self>
    where
        K::Shared: Default,
    {
        let use_index = reader.hasIndex();
        Self::withOptions(reader, Some(list), use_index)
    }
    pub fn withOptions(
        reader: &'a mut dyn SamReader<'input>,
        list: Option<&'a IntervalList>,
        useIndex: bool,
    ) -> LocusResult<Self>
    where
        K::Shared: Default,
    {
        Self::with_shared(reader, list, useIndex, K::Shared::default())
    }
    pub(super) fn with_shared(
        reader: &'a mut dyn SamReader<'input>,
        list: Option<&'a IntervalList>,
        useIndex: bool,
        shared: K::Shared,
    ) -> LocusResult<Self> {
        let header = reader
            .getFileHeader()
            .ok_or_else(|| Failure::state("File reader is closed"))?
            .tryClone()
            .map_err(SamReaderError::from)?;
        let class = K::NAME;
        match header.getSortOrder(){
            SortOrder::coordinate=>(),
            SortOrder::unsorted=>Log::getInstance("AbstractLocusIterator").warn([format!(
                "{class} constructed with samReader that has SortOrder == unsorted.  Assuming SAM is coordinate sorted, but exceptions may occur if it is not."
            )]),
            _=>return Err(Failure::sam(format!("{class} cannot operate on a SAM file that is not coordinate sorted."))),
        }
        let (intervals, mask) = if let Some(list) = list {
            if let Err(e) = SequenceUtil::assertSequenceDictionariesEqual(
                list.getHeader().getSequenceDictionary(),
                header.getSequenceDictionary(),
            ) {
                return Err(Failure::Dictionaries(SequenceListsDifferException::withMessageAndCause(
                    format!("The sequence dictionary of the interval list file differs from the sequence dictionary of the input SAM file: ({})",reader.getResourceDescription()),e
                )));
            }
            let intervals = list
                .uniqued()
                .map_err(Failure::sam)?
                .into_iter()
                .collect::<Vec<_>>();
            let mask = IntervalListReferenceSequenceMask::new(list).map_err(Failure::sam)?;
            (Some(intervals), Some(mask))
        } else {
            (None, None)
        };
        let detector = if K::EDGE {
            intervals
                .as_deref()
                .map(OverlapDetector::create)
                .transpose()
                .map_err(Failure::sam)?
        } else {
            None
        };
        Ok(Self {
            reader: Some(reader),
            source: None,
            filters: Some(vec![
                Box::new(SecondaryOrSupplementaryFilter::new()),
                Box::new(DuplicateReadFilter::new()),
            ]),
            targets: Targets {
                header,
                intervals,
                detector,
                cursor: 0,
            },
            shared,
            mask,
            use_index: useIndex,
            reference: None,
            peek: None,
            stop: None,
            accumulator: Accumulation::new(),
            current: None,
            lent: false,
            deferred_error: None,
            quality: i32::MIN,
            mapping_quality: i32::MIN,
            include_non_pf: true,
            emit_uncovered: true,
            max_reads: i32::MAX,
            warned: false,
            indels: false,
            last_reference: 0,
            last_position: 0,
            finished: false,
        })
    }
    pub fn getHeader(&self) -> &SAMFileHeader {
        &self.targets.header
    }
    pub fn getIntervals(&self) -> Option<&[Interval]> {
        self.targets.intervals.as_deref()
    }
    pub fn startWithInsertion(cigar: &Cigar) -> bool {
        starts_with_insertion(cigar)
    }

    /// Start iteration once. The first call to hasNext or nextLocus starts
    /// iteration implicitly if necessary.
    pub fn iterator(&mut self) -> LocusResult<&mut Self> {
        let reader = self.reader.take().ok_or_else(|| {
            Failure::state(format!(
                "Cannot call iterator() more than once on {}",
                K::NAME
            ))
        })?;
        let source = if let Some(intervals) = &self.targets.intervals {
            SamReadIterator::new(
                SamRecordIntervalIteratorFactory::new().makeSamRecordIntervalIterator(
                    reader,
                    intervals,
                    self.use_index,
                )?,
            )
        } else {
            reader.iterator()?
        };
        let mut input = if let Some(filters) = self.filters.take() {
            Input::Filtered(Box::new(FilteringSamIterator::fromReader(
                source,
                AggregateFilter::new(filters),
                false,
            )?))
        } else {
            Input::Plain(Box::new(source))
        };
        self.peek = input.pull()?;
        self.source = Some(input);
        Ok(self)
    }
    pub fn close(&mut self) -> LocusResult<()> {
        let input=self.source.as_mut().ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.util.PeekableIterator.close()\" because \"this.samIterator\" is null".into()
        ))?;
        input.close();
        Ok(())
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "Can not remove records from a SAM file via an iterator!",
        )))
    }
    fn advance(&mut self) -> LocusResult<()> {
        self.peek = self
            .source
            .as_mut()
            .ok_or_else(|| Failure::state("Iterator not initialized"))?
            .pull()?;
        Ok(())
    }
    fn reference(&mut self, index: i32) -> LocusResult<&Arc<SAMSequenceRecord>> {
        if self
            .reference
            .as_ref()
            .is_none_or(|r| r.getSequenceIndex() != index)
        {
            self.reference = Some(self.find_reference(index)?);
        }
        Ok(self.reference.as_ref().expect("reference was found"))
    }
    fn find_reference(&self, index: i32) -> LocusResult<Arc<SAMSequenceRecord>> {
        let r = self
            .targets
            .header
            .getSequenceByIndex(index)
            .ok_or_else(|| {
                Failure::Index(format!(
                    "Index {index} out of bounds for length {}",
                    self.targets.header.getSequenceDictionary().size()
                ))
            })?;
        Ok(Arc::new(r.clone()))
    }
    fn with_mask<T>(&self, f: impl FnOnce(&dyn ReferenceSequenceMask) -> T) -> T {
        match &self.mask {
            Some(mask) => f(mask),
            None => f(&WholeGenomeReferenceSequenceMask::fromHeader(
                &self.targets.header,
            )),
        }
    }
    // The methods from here to next_inner put a locus into `current` and return true, or they return
    // false if they have none.
    fn next_uncovered(&mut self, stop: LocusImpl) -> LocusResult<bool> {
        let max = self.with_mask(|m| m.getMaxSequenceIndex());
        while self.last_reference <= stop.getSequenceIndex() && self.last_reference <= max {
            let same = self.last_reference == stop.getSequenceIndex();
            if same && self.last_position.wrapping_add(1) >= stop.getPosition() {
                break;
            }
            let next = self
                .with_mask(|m| m.nextPosition(self.last_reference, self.last_position))
                .map_err(Failure::mask)?;
            if next == -1 {
                if same {
                    self.last_position = stop.getPosition();
                    break;
                }
                self.last_reference = self.last_reference.wrapping_add(1);
                self.last_position = 0;
            } else if !same || next < stop.getPosition() {
                self.last_position = next;
                let used = self.accumulator.free.pop();
                let reference = self.reference(self.last_reference)?;
                self.current = Some(new_or_used(used, reference, next));
                return Ok(true);
            } else {
                break;
            }
        }
        Ok(false)
    }
    fn emit_before(&mut self, stop: LocusImpl) -> LocusResult<bool> {
        self.accumulator.remove_skipped(stop);
        let Some(locus) = self.accumulator.front() else {
            return Ok(false);
        };
        if LocusComparator::new().compare(&stop, &locus) <= 0 {
            return Ok(false);
        }
        if self.emit_uncovered && self.next_uncovered(locus)? {
            return Ok(true);
        }
        self.pop_locus(locus)
    }
    /// Take the first locus from the accumulator. It is returned if it is in the mask.
    fn pop_locus(&mut self, locus: LocusImpl) -> LocusResult<bool> {
        let entry = self.accumulator.pop();
        let in_mask = self
            .with_mask(|m| m.get(locus.getSequenceIndex(), locus.getPosition()))
            .map_err(Failure::mask)?;
        self.last_reference = locus.getSequenceIndex();
        self.last_position = locus.getPosition();
        if in_mask {
            self.current = entry;
        } else {
            self.accumulator.recycle(entry);
        }
        Ok(self.current.is_some())
    }
    fn make_room(&mut self, stop: LocusImpl) -> LocusResult<bool> {
        while let Some(first) = self.accumulator.front() {
            if first.getSequenceIndex() == stop.getSequenceIndex()
                && LocusComparator::new().compare(&first, &stop) >= -1
            {
                break;
            }
            if self.emit_before(stop)? {
                return Ok(true);
            }
            if self.accumulator.first() == Some(first.getPosition()) {
                return Err(Failure::sam("Stuck in infinite loop"));
            }
        }
        Ok(false)
    }
    // Equivalence: EQH-LOCUS-PAGES
    /// The usual case of [`Self::make_room`] in one step: the first locus of the accumulator
    /// has reads, lies before the next record and follows the locus returned last. Then there is
    /// nothing to skip and no uncovered position to return.
    fn next_adjacent(&mut self) -> LocusResult<bool> {
        let (Some(stop), Some(first)) = (self.stop, self.accumulator.front()) else {
            return Ok(false);
        };
        let (index, position) = (first.getSequenceIndex(), first.getPosition());
        if index != stop.getSequenceIndex()
            || i64::from(position) >= i64::from(stop.getPosition()) - 1
            || index != self.last_reference
            || Some(position) != self.last_position.checked_add(1)
            || self.accumulator.front_entry().is_none()
        {
            return Ok(false);
        }
        self.pop_locus(first)
    }
    /// Accumulate the next record, unless loci before it are still to be returned.
    fn place(&mut self, record: &Arc<SAMRecord>) -> LocusResult<Placed> {
        let index = record.getReferenceIndex()?;
        if index == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            return Ok(Placed::NoReference);
        }
        if record.getReadUnmappedFlag()
            || record.getMappingQuality() < self.mapping_quality
            || (!self.include_non_pf && record.getReadFailsVendorQualityCheckFlag())
        {
            return Ok(Placed::Done);
        }
        let start = record.getAlignmentStart();
        let stop = LocusImpl::new(index, start);
        if self.make_room(stop)? {
            self.stop = Some(stop);
            return Ok(Placed::Later);
        }
        if let Some(front) = self.accumulator.front() {
            if front.getSequenceIndex() != index || start.wrapping_sub(front.getPosition()) > 1 {
                return Err(Failure::state(
                    "Accumulator should be empty or aligned with current or previous SAMRecord",
                ));
            }
        }
        self.reference(index)?;
        let reference = self.reference.as_ref().expect("reference was found");
        if self.accumulator.at_limit(self.max_reads) {
            if !self.warned {
                self.warned = true;
                Log::getInstance("AbstractLocusIterator").warn([format!(
                    "We have encountered greater than {} reads at position {}:{} and will ignore the remaining reads at this position.  Note that further warnings will be suppressed.",
                    self.max_reads,reference.getSequenceName().unwrap_or("null"),self.accumulator.first().unwrap_or(start)
                )]);
            }
        } else {
            K::accumulate(
                &mut self.accumulator,
                &mut self.targets,
                &mut self.shared,
                reference,
                record,
                self.quality,
                self.indels,
            )?;
        }
        Ok(Placed::Done)
    }
    fn next_inner(&mut self) -> LocusResult<bool> {
        if self.source.is_none() {
            self.iterator()?;
        }
        if self.next_adjacent()? {
            return Ok(true);
        }
        while !self.finished {
            let Some(record) = self.peek.take() else {
                break;
            };
            // The record stays the next one until it is accumulated or passed over.
            let placed = self.place(&record);
            self.peek = Some(record);
            match placed? {
                Placed::Later => return Ok(true),
                Placed::Done => {
                    self.stop = None;
                    self.advance()?;
                }
                Placed::NoReference => self.finished = true,
            }
        }
        let end = LocusImpl::new(i32::MAX, i32::MAX);
        while let Some(first) = self.accumulator.first() {
            if self.emit_before(end)? {
                return Ok(true);
            }
            if self.accumulator.first() == Some(first) {
                return Err(Failure::sam("Stuck in infinite loop"));
            }
        }
        if self.emit_uncovered {
            let (index, end) = self.with_mask(|m| (m.getMaxSequenceIndex(), m.getMaxPosition()));
            let end = end.map_err(|e| SAMRecordError::NullPointer(e.into()))?;
            let next = self.next_uncovered(LocusImpl::new(index, end.wrapping_add(1)))?;
            if !next {
                // HTSJDK's hasNext() looks at the mask before it reports the
                // end. An interval at an impossible position can fail there.
                self.has_remaining_mask_bases()?;
            }
            return Ok(next);
        }
        Ok(false)
    }
    fn has_remaining_mask_bases(&self) -> LocusResult<bool> {
        if !self.emit_uncovered {
            return Ok(false);
        }
        let max = self.with_mask(|m| m.getMaxSequenceIndex());
        if self.last_reference != max {
            return Ok(self.last_reference < max);
        }
        let next = self
            .with_mask(|m| m.nextPosition(max, self.last_position))
            .map_err(Failure::mask)?;
        Ok(self.last_position < next)
    }
    /// Checked Java next(). Exhaustion returns None, just as HTSJDK returns null.
    pub fn nextLocus(&mut self) -> LocusResult<Option<K>> {
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        self.end_loan();
        if self.current.is_none() {
            self.next_inner()?;
        }
        Ok(self.current.take())
    }
    // Equivalence: EQH-LOCUS-PAGES
    /// As [`Self::nextLocus`], but the iterator keeps the locus and its storage serves again.
    pub fn lendLocus(&mut self) -> LocusResult<Option<&K>> {
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        self.end_loan();
        if self.current.is_none() {
            self.next_inner()?;
        }
        self.lent = true;
        Ok(self.current.as_ref())
    }
    fn end_loan(&mut self) {
        if self.lent {
            let used = self.current.take();
            self.accumulator.recycle(used);
            self.lent = false;
        }
    }
    pub fn hasNext(&mut self) -> LocusResult<bool> {
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        if self.source.is_none() {
            self.iterator()?;
        }
        self.end_loan();
        if self.current.is_some() {
            return Ok(true);
        }
        if self.accumulator.first().is_none()
            && (self.finished || self.peek.is_none())
            && !self.has_remaining_mask_bases()?
        {
            return Ok(false);
        }
        self.next_inner()
    }
    pub fn setSamFilters(&mut self, filters: Option<Vec<Box<dyn SamRecordFilter + 'a>>>) {
        self.filters = filters;
    }
    pub fn getQualityScoreCutoff(&self) -> i32 {
        self.quality
    }
    pub fn setQualityScoreCutoff(&mut self, value: i32) -> LocusResult<()> {
        if K::EDGE {
            return Err(Failure::unsupported(
                "Quality filtering is not supported for EdgeReadIterator.",
            ));
        }
        self.quality = value;
        Ok(())
    }
    pub fn getMappingQualityScoreCutoff(&self) -> i32 {
        self.mapping_quality
    }
    pub fn setMappingQualityScoreCutoff(&mut self, value: i32) {
        self.mapping_quality = value;
    }
    pub fn isIncludeNonPfReads(&self) -> bool {
        self.include_non_pf
    }
    pub fn setIncludeNonPfReads(&mut self, value: bool) {
        self.include_non_pf = value;
    }
    pub fn isEmitUncoveredLoci(&self) -> bool {
        self.emit_uncovered
    }
    pub fn setEmitUncoveredLoci(&mut self, value: bool) -> LocusResult<()> {
        if K::EDGE && value != self.emit_uncovered {
            return Err(Failure::unsupported(
                "EdgeReadIterator doesn't support work with skipping uncovered bases.",
            ));
        }
        self.emit_uncovered = value;
        Ok(())
    }
    pub fn getMaxReadsToAccumulatePerLocus(&self) -> i32 {
        self.max_reads
    }
    pub fn setMaxReadsToAccumulatePerLocus(&mut self, value: i32) -> LocusResult<()> {
        if K::EDGE {
            return Err(Failure::unsupported(
                "Locus cap is not supported for EdgeReadIterator.",
            ));
        }
        self.max_reads = value;
        Ok(())
    }
    pub fn isIncludeIndels(&self) -> bool {
        self.indels
    }
    pub fn setIncludeIndels(&mut self, value: bool) -> LocusResult<()> {
        if !K::INDELS && value != self.indels {
            return Err(Failure::unsupported(format!(
                "Indels accumulation is not supported for {}.",
                K::NAME
            )));
        }
        self.indels = value;
        Ok(())
    }
}
impl<K: LocusModel> Iterator for AbstractLocusIterator<'_, '_, K> {
    type Item = LocusResult<K>;
    fn next(&mut self) -> Option<Self::Item> {
        self.nextLocus().transpose()
    }
}
impl<K: LocusModel> CloseableIterator for AbstractLocusIterator<'_, '_, K> {
    fn hasNext(&mut self) -> bool {
        if self.deferred_error.is_some() {
            return true;
        }
        match Self::hasNext(self) {
            Ok(result) => result,
            Err(e) => {
                self.deferred_error = Some(e);
                true
            }
        }
    }
    fn close(&mut self) {
        let _ = Self::close(self);
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Self::remove(self)
    }
}
