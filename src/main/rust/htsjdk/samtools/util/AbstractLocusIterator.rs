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
//! Input is consumed lazily. Storage for gaps is bounded independently
//! of the length of a reference skip.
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
    CloseableIterator, Interval, IntervalList, IntervalListReferenceSequenceMask, IteratorError,
    Locus, LocusComparator, LocusImpl, Log, OverlapDetector, ReferenceSequenceMask,
    SamRecordIntervalIteratorFactory, SequenceListsDifferException, SequenceUtil,
    WholeGenomeReferenceSequenceMask,
};
use std::{
    collections::{BTreeMap, VecDeque},
    error::Error,
    fmt,
    sync::Arc,
};

#[derive(Debug)]
pub enum LocusIteratorError {
    Record(SAMRecordError),
    Input(FilteringIteratorError),
    Dictionaries(SequenceListsDifferException),
    Index(String),
}
type Failure = LocusIteratorError;
type LocusResult<T> = Result<T, Failure>;
impl LocusIteratorError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Record(e) => e.className(),
            Self::Input(e) => e.className(),
            Self::Dictionaries(e) => e.getClassName(),
            Self::Index(_) => "java.lang.IndexOutOfBoundsException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Input(e) => e.getMessage(),
            Self::Dictionaries(e) => e.getMessage().map(str::to_owned),
            Self::Index(s) => Some(s.clone()),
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
            Self::Index(_) => None,
        }
    }
}

// The two implementations correspond to the package-private abstract
// accumulation methods. Both use the same mask, thresholds and lookahead.
pub(super) trait LocusModel: Locus + Sized {
    const NAME: &'static str;
    const EDGE: bool;
    fn new_locus(sequence: Arc<SAMSequenceRecord>, position: i32) -> Self;
    fn matching_depth(&self) -> i32;
    fn accumulate(
        span: &mut Accumulation<Self>,
        targets: &mut Targets,
        reference: Arc<SAMSequenceRecord>,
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

// The logical accumulator has a slot for every reference position in
// [first,last]. Only non-empty slots are materialized.
pub(super) struct Accumulation<K> {
    reference: Option<Arc<SAMSequenceRecord>>,
    first: i32,
    last: i32,
    // Dense short reads use direct indexing relative to first. On the
    // first distant block, move the active window into the sparse tree.
    // Switch back only when there are no remaining sparse entries.
    window: VecDeque<Option<K>>,
    entries: BTreeMap<i32, K>,
}
impl<K: LocusModel> Accumulation<K> {
    fn new() -> Self {
        Self {
            reference: None,
            first: 0,
            last: 0,
            window: VecDeque::new(),
            entries: BTreeMap::new(),
        }
    }
    pub(super) fn first(&self) -> Option<i32> {
        self.reference.as_ref().map(|_| self.first)
    }
    fn front(&self) -> Option<LocusImpl> {
        self.reference
            .as_ref()
            .map(|r| LocusImpl::new(r.getSequenceIndex(), self.first))
    }
    pub(super) fn extend(
        &mut self,
        reference: Arc<SAMSequenceRecord>,
        first: i32,
        last: i32,
        prepend: bool,
    ) {
        if self.reference.is_none() {
            if first <= last {
                self.reference = Some(reference);
                self.first = first;
                self.last = last;
            }
        } else {
            if prepend {
                // A leading insertion extends the span one position left.
                if !self.window.is_empty() {
                    self.window.push_front(None);
                }
                self.first = first;
            }
            self.last = self.last.max(last);
        }
    }
    pub(super) fn at(&mut self, position: i32) -> LocusResult<&mut K> {
        let index = position.wrapping_sub(self.first);
        let size = if self.reference.is_none() {
            0
        } else {
            self.last.wrapping_sub(self.first).wrapping_add(1)
        };
        if index < 0 || index >= size {
            return Err(Failure::Index(format!(
                "Index {index} out of bounds for length {size}"
            )));
        }
        let reference = self
            .reference
            .as_ref()
            .ok_or_else(|| Failure::state("Empty accumulator"))?;
        let index = index as usize;
        if self.entries.is_empty() {
            if index < 1024 {
                if index >= self.window.len() {
                    self.window.resize_with(index + 1, || None);
                }
                return Ok(self.window[index]
                    .get_or_insert_with(|| K::new_locus(reference.clone(), position)));
            }
            for (i, locus) in self.window.drain(..).enumerate() {
                if let Some(locus) = locus {
                    self.entries
                        .insert(self.first.wrapping_add(i as i32), locus);
                }
            }
        }
        Ok(self
            .entries
            .entry(position)
            .or_insert_with(|| K::new_locus(reference.clone(), position)))
    }
    fn remove_skipped(&mut self, stop: LocusImpl) {
        let Some(start) = self.front() else {
            return;
        };
        if LocusComparator::new().compare(&start, &stop) >= 0 {
            return;
        }
        // The stop may lie in an empty run. Discard only holes strictly
        // before it, just like the sparse lower bound below.
        while let Some(entry) = self.window.front() {
            if entry.is_some()
                || (start.getSequenceIndex() == stop.getSequenceIndex()
                    && self.first >= stop.getPosition())
            {
                return;
            }
            self.window.pop_front();
            self.first = self.first.wrapping_add(1);
        }
        let next = self
            .entries
            .first_key_value()
            .map(|(&position, _)| position);
        let boundary = if start.getSequenceIndex() == stop.getSequenceIndex() {
            Some(stop.getPosition())
        } else {
            None
        };
        match next.into_iter().chain(boundary).min() {
            Some(p) if p <= self.last => self.first = p,
            _ => self.reference = None,
        }
    }
    fn pop(&mut self) -> Option<K> {
        let item = if self.window.is_empty() {
            self.entries.remove(&self.first)
        } else {
            self.window.pop_front().flatten()
        };
        if self.first == self.last {
            self.reference = None;
        } else {
            self.first = self.first.wrapping_add(1);
        }
        item
    }
    fn at_limit(&self, limit: i32) -> bool {
        let entry = match self.window.front() {
            Some(item) => item.as_ref(),
            None => self.entries.get(&self.first),
        };
        self.reference.is_some() && entry.map_or(0, |k| k.matching_depth()) >= limit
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

/// Stateful traversal shared by SamLocusIterator and EdgeReadIterator.
/// The reader is borrowed exclusively and the optional interval list is
/// borrowed for the same traversal. Returned loci own their shared records.
pub struct AbstractLocusIterator<'a, 'input, K> {
    reader: Option<&'a mut dyn SamReader<'input>>,
    source: Option<Input<'a>>,
    filters: Option<Vec<Box<dyn SamRecordFilter + 'a>>>,
    targets: Targets,
    mask: Option<IntervalListReferenceSequenceMask<'a>>,
    use_index: bool,
    reference: Option<Arc<SAMSequenceRecord>>,
    peek: Option<Arc<SAMRecord>>,
    accumulator: Accumulation<K>,
    pending: Option<K>,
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
    pub fn new(reader: &'a mut dyn SamReader<'input>) -> LocusResult<Self> {
        let use_index = reader.hasIndex();
        Self::withOptions(reader, None, use_index)
    }
    pub fn withIntervals(
        reader: &'a mut dyn SamReader<'input>,
        list: &'a IntervalList,
    ) -> LocusResult<Self> {
        let use_index = reader.hasIndex();
        Self::withOptions(reader, Some(list), use_index)
    }
    pub fn withOptions(
        reader: &'a mut dyn SamReader<'input>,
        list: Option<&'a IntervalList>,
        useIndex: bool,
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
            mask,
            use_index: useIndex,
            reference: None,
            peek: None,
            accumulator: Accumulation::new(),
            pending: None,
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
    fn reference(&mut self, index: i32) -> LocusResult<Arc<SAMSequenceRecord>> {
        if let Some(r) = &self.reference {
            if r.getSequenceIndex() == index {
                return Ok(r.clone());
            }
        }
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
        let sequence = Arc::new(r.clone());
        self.reference = Some(sequence.clone());
        Ok(sequence)
    }
    fn with_mask<T>(&self, f: impl FnOnce(&dyn ReferenceSequenceMask) -> T) -> T {
        match &self.mask {
            Some(mask) => f(mask),
            None => f(&WholeGenomeReferenceSequenceMask::fromHeader(
                &self.targets.header,
            )),
        }
    }
    fn next_uncovered(&mut self, stop: LocusImpl) -> LocusResult<Option<K>> {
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
                return Ok(Some(K::new_locus(
                    self.reference(self.last_reference)?,
                    next,
                )));
            } else {
                break;
            }
        }
        Ok(None)
    }
    fn emit_before(&mut self, stop: LocusImpl) -> LocusResult<Option<K>> {
        // A populated window head has no leading holes to discard.
        if !matches!(self.accumulator.window.front(), Some(Some(_))) {
            self.accumulator.remove_skipped(stop);
        }
        let Some(locus) = self.accumulator.front() else {
            return Ok(None);
        };
        if LocusComparator::new().compare(&stop, &locus) <= 0 {
            return Ok(None);
        }
        // next_uncovered cannot emit between adjacent positions on
        // the same sequence. Avoid querying the mask for its maximum.
        if self.emit_uncovered
            && (self.last_reference != locus.getSequenceIndex()
                || self.last_position.wrapping_add(1) < locus.getPosition())
        {
            if let Some(uncovered) = self.next_uncovered(locus)? {
                return Ok(Some(uncovered));
            }
        }
        let entry = self.accumulator.pop();
        let in_mask = self
            .with_mask(|m| m.get(locus.getSequenceIndex(), locus.getPosition()))
            .map_err(Failure::mask)?;
        self.last_reference = locus.getSequenceIndex();
        self.last_position = locus.getPosition();
        Ok(if in_mask { entry } else { None })
    }
    fn make_room(&mut self, stop: LocusImpl) -> LocusResult<Option<K>> {
        while let Some(first) = self.accumulator.front() {
            if first.getSequenceIndex() == stop.getSequenceIndex()
                && LocusComparator::new().compare(&first, &stop) >= -1
            {
                break;
            }
            if let Some(next) = self.emit_before(stop)? {
                return Ok(Some(next));
            }
            if self.accumulator.first() == Some(first.getPosition()) {
                return Err(Failure::sam("Stuck in infinite loop"));
            }
        }
        Ok(None)
    }
    fn next_inner(&mut self) -> LocusResult<Option<K>> {
        if self.source.is_none() {
            self.iterator()?;
        }
        while !self.finished {
            let Some(record) = self.peek.as_ref() else {
                break;
            };
            let index = record.getReferenceIndex()?;
            if index == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
                self.finished = true;
                break;
            }
            if record.getReadUnmappedFlag()
                || record.getMappingQuality() < self.mapping_quality
                || (!self.include_non_pf && record.getReadFailsVendorQualityCheckFlag())
            {
                self.advance()?;
                continue;
            }
            let start = record.getAlignmentStart();
            if let Some(next) = self.make_room(LocusImpl::new(index, start))? {
                return Ok(Some(next));
            }
            if let Some(front) = self.accumulator.front() {
                if front.getSequenceIndex() != index || start.wrapping_sub(front.getPosition()) > 1
                {
                    return Err(Failure::state(
                        "Accumulator should be empty or aligned with current or previous SAMRecord",
                    ));
                }
            }
            let reference = self.reference(index)?;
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
                    reference,
                    // make_room may return many loci before this read
                    // is consumed. Neither it nor reference changes peek.
                    self.peek.as_ref().expect("current read"),
                    self.quality,
                    self.indels,
                )?;
            }
            self.advance()?;
        }
        let end = LocusImpl::new(i32::MAX, i32::MAX);
        while let Some(first) = self.accumulator.first() {
            if let Some(next) = self.emit_before(end)? {
                return Ok(Some(next));
            }
            if self.accumulator.first() == Some(first) {
                return Err(Failure::sam("Stuck in infinite loop"));
            }
        }
        if self.emit_uncovered {
            let (index, end) = self.with_mask(|m| (m.getMaxSequenceIndex(), m.getMaxPosition()));
            let end = end.map_err(|e| SAMRecordError::NullPointer(e.into()))?;
            return self.next_uncovered(LocusImpl::new(index, end.wrapping_add(1)));
        }
        Ok(None)
    }
    /// Checked Java next(). Exhaustion returns None, just as HTSJDK returns null.
    pub fn nextLocus(&mut self) -> LocusResult<Option<K>> {
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        if self.pending.is_some() {
            return Ok(self.pending.take());
        }
        self.next_inner()
    }
    pub fn hasNext(&mut self) -> LocusResult<bool> {
        if let Some(error) = self.deferred_error.take() {
            return Err(error);
        }
        if self.source.is_none() {
            self.iterator()?;
        }
        if self.pending.is_some() {
            return Ok(true);
        }
        if self.accumulator.first().is_none() && (self.finished || self.peek.is_none()) {
            if !self.emit_uncovered {
                return Ok(false);
            }
            let max = self.with_mask(|m| m.getMaxSequenceIndex());
            if self.last_reference > max {
                return Ok(false);
            }
            if self.last_reference == max
                && self.last_position
                    >= self
                        .with_mask(|m| m.nextPosition(max, self.last_position))
                        .map_err(Failure::mask)?
            {
                return Ok(false);
            }
        }
        self.pending = self.next_inner()?;
        Ok(self.pending.is_some())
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
        if K::EDGE && value != self.indels {
            return Err(Failure::unsupported(
                "Indels accumulation is not supported for EdgeReadIterator.",
            ));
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

#[cfg(test)]
mod window_tests {
    use super::*;
    use crate::htsjdk::samtools::util::LocusInfo;

    #[test]
    fn sparse_promotion_and_leading_insertion() {
        let mut sequence = SAMSequenceRecord::new("x", 2_000_000).unwrap();
        sequence.setSequenceIndex(0);
        let r = Arc::new(sequence);
        let mut span = Accumulation::<LocusInfo>::new();
        span.extend(r.clone(), 10, 40, false);
        span.at(12).unwrap();
        span.at(30).unwrap();
        span.extend(r.clone(), 9, 40, true);
        span.at(9).unwrap();
        assert_eq!(span.pop().unwrap().getPosition(), 9);
        span.remove_skipped(LocusImpl::new(0, 11));
        assert_eq!(span.first(), Some(11));
        span.remove_skipped(LocusImpl::new(0, 31));
        assert_eq!(span.pop().unwrap().getPosition(), 12);
        span.extend(r.clone(), 13, 1_000_000, false);
        span.at(1_000_000).unwrap();
        span.at(29).unwrap();
        for expected in [29, 30, 1_000_000] {
            span.remove_skipped(LocusImpl::new(1, 1));
            assert_eq!(span.pop().unwrap().getPosition(), expected);
        }
        assert_eq!(span.first(), None);
        span.extend(r, 1, 2, false);
        span.at(2).unwrap();
        assert!(span.at(3).is_err());
        span.remove_skipped(LocusImpl::new(1, 1));
        assert_eq!(span.pop().unwrap().getPosition(), 2);
        assert_eq!(span.first(), None);
    }

    #[test]
    fn dense_boundary_preserves_depth_holes_and_sparse_reuse() {
        use crate::htsjdk::samtools::util::RecordAndOffset;
        let mut reference = SAMSequenceRecord::new("x", 2000).unwrap();
        reference.setSequenceIndex(0);
        let reference = Arc::new(reference);
        let read = Arc::new(SAMRecord::new(None));
        for index in [0, 1, 1022, 1023, 1024, 1025] {
            let mut span = Accumulation::<LocusInfo>::new();
            assert!(!span.at_limit(0));
            assert!(span.at(1).is_err());
            span.remove_skipped(LocusImpl::new(1, 1));
            span.extend(reference.clone(), 5, 4, false);
            assert_eq!(span.first(), None);
            let end = 5 + index;
            span.extend(reference.clone(), 5, end, false);
            assert!(span.at(4).is_err());
            assert!(span.at(end + 1).is_err());
            span.at(end)
                .unwrap()
                .add(RecordAndOffset::new(read.clone(), 0));
            assert_eq!(span.entries.is_empty(), index < 1024);
            assert_eq!(span.at_limit(1), index == 0);
            span.extend(reference.clone(), 4, end, true);
            assert!(!span.at_limit(1));
            // Revisit the right edge after shifting the origin. The last
            // dense offset now requires promotion, retaining its depth.
            assert_eq!(span.at(end).unwrap().size(), 1);
            assert_eq!(span.entries.is_empty(), index + 1 < 1024);
            span.at(4).unwrap().addInserted(read.clone(), 0);
            assert!(!span.at_limit(1));
            assert_eq!(span.pop().unwrap().getPosition(), 4);
            span.remove_skipped(LocusImpl::new(0, end));
            assert_eq!(span.first(), Some(end));
            assert!(span.at_limit(1));
            assert!(!span.at_limit(2));
            assert_eq!(span.pop().unwrap().getPosition(), end);
            assert_eq!(span.first(), None);
            span.extend(reference.clone(), 1, 1, false);
            span.at(1).unwrap();
            assert_eq!(span.window.len(), 1);
            assert_eq!(span.pop().unwrap().getPosition(), 1);
            assert_eq!(span.first(), None);
        }
    }
}
