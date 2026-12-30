/*******************************************************************************
 * Copyright 2013-2016 EMBL-EBI
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *   http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License countingInputStream distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 ******************************************************************************/

//! Iterate over CRAM records, with a reusable reference fragment and
//! decompressor cache. Indexed reads select containers here. Exact record
//! filtering is performed by CRAMFileReader.
#![allow(non_snake_case)]
use super::{
    cram::{
        build::{
            CRAMReferenceCache, CRAMReferenceRegion, CramContainerIterator,
            CramSpanContainerIterator,
        },
        io::{CramInput, InputStreamUtils},
        r#ref::CRAMReferenceSource,
        structure::{CompressorCache, Container, CramHeader},
    },
    seekablestream::SeekableStream,
    util::{CloseableIterator, IteratorError},
    QueryInterval, SAMFileHeader, SAMRecord, SAMSequenceRecord, SAMUtils, SAMUtilsError,
    SamReadIterator, SamReaderError, SortOrder, ValidationStringency,
};
use std::{
    any::Any,
    cell::RefCell,
    io::{self, Read},
    rc::Rc,
    sync::Arc,
};

type Result<T> = std::result::Result<T, SamReaderError>;
type Source = Arc<dyn Any + Send + Sync>;
/// Factory-created readers retain their source even when the factory is
/// dropped or configured with a different source for later calls.
#[derive(Clone)]
pub(super) struct SharedReference(Rc<RefCell<Box<dyn CRAMReferenceSource>>>);
impl SharedReference {
    pub(super) fn new(source: Box<dyn CRAMReferenceSource>) -> Self {
        Self(Rc::new(RefCell::new(source)))
    }
}
impl CRAMReferenceSource for SharedReference {
    fn getReferenceBases(
        &mut self,
        seq: &SAMSequenceRecord,
        variants: bool,
    ) -> std::result::Result<Option<Vec<u8>>, String> {
        self.0
            .try_borrow_mut()
            .map_err(|_| "Reference source is already in use")?
            .getReferenceBases(seq, variants)
    }
    fn getReferenceBasesByRegion(
        &mut self,
        seq: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> std::result::Result<Option<Vec<u8>>, String> {
        self.0
            .try_borrow_mut()
            .map_err(|_| "Reference source is already in use")?
            .getReferenceBasesByRegion(seq, start, length)
    }
}

#[derive(Clone)]
pub(super) enum Reference<'a> {
    Borrowed(Rc<RefCell<&'a mut dyn CRAMReferenceSource>>),
    Owned(SharedReference),
}
impl<'a> Reference<'a> {
    pub(super) fn borrowed(source: &'a mut dyn CRAMReferenceSource) -> Self {
        Self::Borrowed(Rc::new(RefCell::new(source)))
    }
    fn with<T>(&self, use_source: impl FnOnce(&mut dyn CRAMReferenceSource) -> T) -> Result<T> {
        let busy = |_| SamReaderError::illegal_state("Reference source is already in use");
        Ok(match self {
            Self::Borrowed(source) => use_source(&mut **source.try_borrow_mut().map_err(busy)?),
            Self::Owned(source) => use_source(&mut **source.0.try_borrow_mut().map_err(busy)?),
        })
    }
}

trait Containers {
    fn take_container(&mut self) -> io::Result<Option<Container>>;
    fn close(&mut self);
}
impl<S: CramInput> Containers for CramContainerIterator<S> {
    fn take_container(&mut self) -> io::Result<Option<Container>> {
        Ok(if self.hasNext()? {
            self.nextContainer()
        } else {
            None
        })
    }
    fn close(&mut self) {
        let _ = self.close_input();
    }
}
impl<S: SeekableStream> Containers for CramSpanContainerIterator<S> {
    fn take_container(&mut self) -> io::Result<Option<Container>> {
        if self.hasNext()? {
            self.nextContainer().map(Some)
        } else {
            Ok(None)
        }
    }
    fn close(&mut self) {
        let _ = Self::close(self);
    }
}

// SamReaderFactory wraps ordinary input and seekable input differently.
// A closed BufferedInputStream fails, but SeekableBufferedStream closes only
// the delegate, leaving its buffer readable. File-backed iterators reopen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BufferedInput {
    Other,
    Open,
    Seekable,
    ClosedBeforeRead,
}

pub struct CRAMIterator<'a> {
    stream: Box<dyn Containers + 'a>,
    header: CramHeader,
    sam: Arc<SAMFileHeader>,
    source: Reference<'a>,
    fragment: Option<CRAMReferenceCache>,
    cache: CompressorCache,
    intervals: Option<Vec<QueryInterval>>,
    policy: Option<ValidationStringency>,
    records: std::vec::IntoIter<SAMRecord>,
    cursor: usize,
    number: i64,
    first: i64,
    reader: Option<Source>,
    done: bool,
    buffered_input: BufferedInput,
    pending_error: Option<SamReaderError>,
}
impl<'a> CRAMIterator<'a> {
    pub fn new(
        input: impl CramInput + 'a,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: impl Into<Option<ValidationStringency>>,
    ) -> Result<Self> {
        Self::shared(input, Reference::borrowed(reference), policy.into())
    }
    pub fn fromReader(
        input: impl Read + 'a,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: impl Into<Option<ValidationStringency>>,
    ) -> Result<Self> {
        Self::new(InputStreamUtils::fromReader(input), reference, policy)
    }
    pub(super) fn shared(
        input: impl CramInput + 'a,
        source: Reference<'a>,
        policy: Option<ValidationStringency>,
    ) -> Result<Self> {
        let stream = CramContainerIterator::new(input)?;
        let first = stream.getCount();
        let header = stream
            .getCramHeader()
            .expect("open container stream")
            .clone();
        let sam = stream.sharedSamFileHeader();
        Ok(Self::init(
            Box::new(stream),
            header,
            sam,
            source,
            policy,
            first,
            None,
        ))
    }
    pub fn fromFileSpan(
        input: impl SeekableStream + 'a,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: impl Into<Option<ValidationStringency>>,
        intervals: Option<&[QueryInterval]>,
        coordinates: &[i64],
    ) -> Result<Self> {
        Self::span(
            input,
            Reference::borrowed(reference),
            policy.into(),
            intervals,
            coordinates,
        )
    }
    pub(super) fn span(
        input: impl SeekableStream + 'a,
        source: Reference<'a>,
        policy: Option<ValidationStringency>,
        intervals: Option<&[QueryInterval]>,
        coordinates: &[i64],
    ) -> Result<Self> {
        let stream = CramSpanContainerIterator::fromFileSpan(input, coordinates)?;
        let header = stream.getCramHeader().expect("open span stream").clone();
        let sam = stream.sharedSamFileHeader();
        // The span iterator reads the seekable source directly, so the
        // separate counter allocated by the Java constructor stays at zero.
        Ok(Self::init(
            Box::new(stream),
            header,
            sam,
            source,
            policy,
            0,
            intervals.map(<[_]>::to_vec),
        ))
    }
    fn init(
        stream: Box<dyn Containers + 'a>,
        header: CramHeader,
        sam: Arc<SAMFileHeader>,
        source: Reference<'a>,
        policy: Option<ValidationStringency>,
        first: i64,
        intervals: Option<Vec<QueryInterval>>,
    ) -> Self {
        Self {
            stream,
            header,
            sam,
            source,
            fragment: None,
            cache: CompressorCache::new(),
            intervals,
            policy,
            records: Vec::new().into_iter(),
            cursor: 0,
            number: 0,
            first,
            reader: None,
            done: false,
            buffered_input: BufferedInput::Other,
            pending_error: None,
        }
    }

    fn containerMatchesQuery(&self, container: &Container) -> bool {
        let Some(queries) = self.intervals.as_ref() else {
            return true;
        };
        let ctx = container.getAlignmentContext();
        let reference = ctx.getReferenceContext();
        if !reference.isMappedSingleRef() {
            return true;
        }
        let target = QueryInterval {
            referenceIndex: reference.getReferenceContextID(),
            start: ctx.getAlignmentStart(),
            end: ctx
                .getAlignmentStart()
                .wrapping_add(ctx.getAlignmentSpan())
                .wrapping_sub(1),
        };
        // Match Arrays.binarySearch's lower midpoint, including for
        // symbolic ends and non-disjoint input intervals.
        let (mut low, mut high) = (0, queries.len());
        while low < high {
            let mid = low + (high - low - 1) / 2;
            let q = &queries[mid];
            let mut cmp = q.referenceIndex.wrapping_sub(target.referenceIndex);
            if cmp == 0 {
                cmp = if q.end <= 0 {
                    if target.end <= q.start {
                        -1
                    } else {
                        0
                    }
                } else if target.overlaps(q) {
                    0
                } else {
                    q.compareTo(&target)
                };
            }
            match cmp.cmp(&0) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return true,
            }
        }
        false
    }
    fn fill(&mut self) -> Result<bool> {
        while !self.done && self.cursor >= self.records.len() {
            if self.buffered_input == BufferedInput::ClosedBeforeRead {
                return Err(SamReaderError::Io(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "java.io.IOException: Stream closed",
                )));
            }
            let Some(container) = self.stream.take_container()? else {
                // A previously observed EOF stays an EOF after close.
                self.buffered_input = BufferedInput::Other;
                self.records = Vec::new().into_iter();
                self.cursor = 0;
                return Ok(false);
            };
            if container.isEOF() {
                self.done = true;
                self.records = Vec::new().into_iter();
                return Ok(false);
            }
            if !self.containerMatchesQuery(&container) {
                continue;
            }
            self.records = self
                .source
                .with(|source| {
                    let mut region = CRAMReferenceRegion::resume(
                        source,
                        self.sam.getSequenceDictionary(),
                        self.fragment.take(),
                    );
                    let decoded = container.getSAMRecords(
                        self.policy.unwrap_or(ValidationStringency::SILENT),
                        &mut region,
                        &mut self.cache,
                        self.sam.clone(),
                    );
                    self.fragment = Some(region.into_cache());
                    decoded
                })?
                .map_err(|error| {
                    // A missing required reference is a caller error. Neither
                    // corrupt records nor ordinary I/O failures have this marker.
                    if error.kind() == io::ErrorKind::InvalidInput {
                        if let Some(super::SAMRecordError::IllegalArgument(message)) = error
                            .get_ref()
                            .and_then(|e| e.downcast_ref::<super::SAMRecordError>())
                        {
                            return SamReaderError::illegal_argument(message.clone());
                        }
                    }
                    SamReaderError::Io(error)
                })?
                .into_iter();
            self.cursor = 0;
        }
        Ok(!self.done && self.cursor < self.records.len())
    }

    pub fn advanceToAlignmentInContainer(&mut self, reference: i32, position: i32) -> Result<bool> {
        if !self.hasNext()? {
            return Ok(false);
        }
        let mut i = 0;
        for record in self.records.as_slice() {
            // The Java counter skips records from other references. It
            // counts matching references, not positions in the full list.
            if reference != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX
                && record.getReferenceIndex()? != reference
            {
                continue;
            }
            let start = record.getAlignmentStart();
            if (position <= 0 && start == SAMRecord::NO_ALIGNMENT_START)
                || (position > 0 && start >= position)
            {
                self.cursor = i;
                return Ok(true);
            }
            i += 1;
        }
        self.cursor = self.records.len();
        Ok(false)
    }
    pub fn hasNext(&mut self) -> Result<bool> {
        if let Some(err) = self.pending_error.take() {
            return Err(err);
        }
        self.fill()
    }
    pub(super) fn peek_record(&mut self) -> Result<Option<&SAMRecord>> {
        if self.hasNext()? {
            Ok(self.records.as_slice().get(self.cursor))
        } else {
            Ok(None)
        }
    }
    /// Borrow the current record directly from the container cache.
    /// A subsequent advance may return to the same record.
    pub fn nextRecordMut(&mut self) -> Result<Option<&mut SAMRecord>> {
        if !self.hasNext()? {
            return Ok(None);
        }
        let record = &mut self.records.as_mut_slice()[self.cursor];
        self.cursor += 1;
        if self.policy != Some(ValidationStringency::SILENT) {
            let mut errors = record.isValid()?;
            let index = self.number;
            self.number = self.number.wrapping_add(1);
            SAMUtils::processValidationErrors(
                errors.as_deref_mut(),
                index,
                self.policy.unwrap_or(ValidationStringency::SILENT),
            )
            .map_err(|e| match e {
                SAMUtilsError::Record(error) => SamReaderError::Record(error),
                other => SamReaderError::illegal_state(other.to_string()),
            })?;
        }
        Ok(Some(record))
    }
    /// Private interval iterators only move forward. Move out the last
    /// validated match and discard any records skipped by the filter.
    /// A public iterator keeps the entire container for repositioning.
    pub(super) fn take_interval_record(&mut self) -> SAMRecord {
        let consumed = std::mem::take(&mut self.cursor);
        self.records
            .nth(consumed - 1)
            .expect("validated interval record")
    }
    /// Return an owned record. Use nextRecordMut to retain changes if the
    /// same container is revisited with advanceToAlignmentInContainer.
    pub fn nextRecord(&mut self) -> Result<Option<SAMRecord>> {
        Ok(self.nextRecordMut()?.map(|record| record.clone()))
    }
    pub fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Err(IteratorError::RuntimeException(
            "Removal of records not implemented.",
        ))
    }
    pub(super) fn mark_buffered_input(&mut self) {
        self.buffered_input = BufferedInput::Open;
    }
    pub(super) fn mark_buffered_seekable(&mut self) {
        self.buffered_input = BufferedInput::Seekable;
    }
    pub(super) fn prepare_reuse(&mut self) {
        if self.buffered_input == BufferedInput::ClosedBeforeRead {
            // Iterator::next terminates after an I/O failure, but a fresh
            // traversal of this same closed input must see the error again.
            self.done = false;
        }
    }
    pub fn close(&mut self) {
        // Java clears the current list without resetting its iterator. If
        // the cursor is still zero, hasNext tries the following container.
        // After a consumed record the cleared list instead reports EOF.
        if self.buffered_input == BufferedInput::Open && self.cursor == 0 && !self.done {
            self.buffered_input = BufferedInput::ClosedBeforeRead;
        }
        self.records = Vec::new().into_iter();
        self.done |= self.buffered_input != BufferedInput::Seekable || self.cursor != 0;
        self.pending_error = None;
        self.stream.close();
        self.prepare_reuse();
    }
    pub fn getFirstContainerOffset(&self) -> i64 {
        self.first
    }
    pub fn assertSorted(&mut self, order: impl Into<Option<SortOrder>>) -> SamReadIterator<'_> {
        let mut checked = SamReadIterator::new(self);
        checked.assertSorted(order);
        checked
    }
    pub fn getCramHeader(&self) -> &CramHeader {
        &self.header
    }
    pub fn getValidationStringency(&self) -> Option<ValidationStringency> {
        self.policy
    }
    pub fn setValidationStringency(&mut self, policy: impl Into<Option<ValidationStringency>>) {
        self.policy = policy.into();
    }
    pub fn getFileSource(&self) -> Option<&Source> {
        self.reader.as_ref()
    }
    pub fn setFileSource(&mut self, reader: Option<Source>) {
        self.reader = reader;
    }
    pub fn getSAMFileHeader(&self) -> &SAMFileHeader {
        &self.sam
    }
    pub fn sharedSAMFileHeader(&self) -> Arc<SAMFileHeader> {
        self.sam.clone()
    }
}
impl Iterator for CRAMIterator<'_> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        let result = self.nextRecord();
        if matches!(&result, Err(SamReaderError::Io(_))) {
            self.done = true;
        }
        result.transpose()
    }
}
impl CloseableIterator for CRAMIterator<'_> {
    fn hasNext(&mut self) -> bool {
        if self.pending_error.is_some() {
            return true;
        }
        match self.fill() {
            Ok(available) => available,
            Err(e) => {
                self.pending_error = Some(e);
                true
            }
        }
    }
    fn close(&mut self) {
        Self::close(self);
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Self::remove(self)
    }
}
impl CloseableIterator for &mut CRAMIterator<'_> {
    fn hasNext(&mut self) -> bool {
        CloseableIterator::hasNext(&mut **self)
    }
    fn close(&mut self) {
        CRAMIterator::close(self);
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        CRAMIterator::remove(self)
    }
}
