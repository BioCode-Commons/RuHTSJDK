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
        r#ref::{CRAMReferenceSource, ReferenceBases},
        structure::{CompressorCache, Container, CramHeader},
    },
    seekablestream::SeekableStream,
    util::{CloseableIterator, GzipCodec, IteratorError},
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
    fn regionError(&self, message: String) -> io::Error {
        match self.0.try_borrow() {
            Ok(source) => source.regionError(message),
            Err(_) => io::Error::new(io::ErrorKind::InvalidData, message),
        }
    }
    fn getReferenceSnapshot(
        &mut self,
        seq: &SAMSequenceRecord,
    ) -> std::result::Result<Option<Arc<Vec<u8>>>, String> {
        self.0
            .try_borrow_mut()
            .map_err(|_| "Reference source is already in use")?
            .getReferenceSnapshot(seq)
    }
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
    fn regionBases(
        &mut self,
        seq: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> std::result::Result<Option<ReferenceBases>, String> {
        self.0
            .try_borrow_mut()
            .map_err(|_| "Reference source is already in use")?
            .regionBases(seq, start, length)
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
        let _ = Self::close(self);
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

pub struct CRAMIterator<'a> {
    stream: Box<dyn Containers + 'a>,
    ahead: Option<Box<super::cram_ahead::Ahead>>,
    header: CramHeader,
    sam: Arc<SAMFileHeader>,
    source: Reference<'a>,
    fragment: Option<CRAMReferenceCache>,
    cache: CompressorCache,
    intervals: Option<Vec<QueryInterval>>,
    policy: Option<ValidationStringency>,
    /// The records of `container`. Those that `nextRecord` returned are missing.
    records: Vec<Option<SAMRecord>>,
    /// Already normalized. These records have never been returned to a caller.
    pending: Option<super::cram_ahead::Ready>,
    container: Option<Container>,
    cursor: usize,
    number: i64,
    first: i64,
    reader: Option<Source>,
    done: bool,
    pending_error: Option<SamReaderError>,
    /// For the warning about short data.
    name: Option<String>,
}

impl<'a> CRAMIterator<'a> {
    pub fn new(
        input: impl CramInput + 'a,
        reference: &'a mut dyn CRAMReferenceSource,
        policy: impl Into<Option<ValidationStringency>>,
    ) -> Result<Self> {
        Self::shared(input, Reference::borrowed(reference), policy.into(), None)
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
        name: Option<String>,
    ) -> Result<Self> {
        GzipCodec::takeShortMember();
        let stream = CramContainerIterator::new(input)?;
        Container::warn_about_short_data(name.as_deref());
        let first = stream.getCount();
        let header = stream
            .getCramHeader()
            .expect("open container stream")
            .clone();
        let sam = stream.sharedSamFileHeader();
        let mut iterator = Self::init(Box::new(stream), header, sam, source, policy, first, None);
        iterator.name = name;
        Ok(iterator)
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
            None,
        )
    }
    pub(super) fn span(
        input: impl SeekableStream + 'a,
        source: Reference<'a>,
        policy: Option<ValidationStringency>,
        intervals: Option<&[QueryInterval]>,
        coordinates: &[i64],
        name: Option<String>,
    ) -> Result<Self> {
        GzipCodec::takeShortMember();
        let stream = CramSpanContainerIterator::fromFileSpan(input, coordinates)?;
        Container::warn_about_short_data(name.as_deref());
        let header = stream.getCramHeader().expect("open span stream").clone();
        let sam = stream.sharedSamFileHeader();
        // The span iterator reads the seekable source directly, so the
        // separate counter allocated by the Java constructor stays at zero.
        let mut iterator = Self::init(
            Box::new(stream),
            header,
            sam,
            source,
            policy,
            0,
            intervals.map(<[_]>::to_vec),
        );
        iterator.name = name;
        Ok(iterator)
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
            ahead: None,
            header,
            sam,
            source,
            fragment: None,
            cache: CompressorCache::new(),
            intervals,
            policy,
            records: Vec::new(),
            pending: None,
            container: None,
            cursor: 0,
            number: 0,
            first,
            reader: None,
            done: false,
            pending_error: None,
            name: None,
        }
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(super) fn read_ahead(&mut self, mut ahead: super::cram_ahead::Ahead) {
        ahead.start(self.first, self.header.getCRAMVersion());
        self.ahead = Some(Box::new(ahead));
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
    // Equivalence: EQH-CRAM-AHEAD
    fn fill(&mut self) -> Result<bool> {
        while !self.done && self.cursor >= self.records.len() {
            if let Some(ready) = &mut self.pending {
                if let Some(record) = ready.next(&self.sam)? {
                    self.records.push(Some(record));
                    break;
                }
                self.pending.take().unwrap().recycle();
            }
            if let Some(ahead) = &mut self.ahead {
                ahead.fill();
            }
            let next = self.stream.take_container();
            let decoded = self.ahead.as_mut().and_then(|ahead| ahead.take());
            let Some(container) = next? else {
                self.records.clear();
                self.cursor = 0;
                return Ok(false);
            };
            if container.isEOF() {
                self.done = true;
                self.records.clear();
                return Ok(false);
            }
            if !self.containerMatchesQuery(&container) {
                continue;
            }
            let records = self.decode(&container, decoded, true)?;
            if let Some(ready) = &self.pending {
                self.records.clear();
                self.records.reserve(ready.len());
            } else {
                self.records = records.into_iter().map(Some).collect();
            }
            self.container = Some(container);
            self.cursor = 0;
        }
        Ok(!self.done && self.cursor < self.records.len())
    }

    // Equivalence: EQH-CRAM-RECORDS, EQH-CRAM-AHEAD
    fn decode(
        &mut self,
        container: &Container,
        ahead: Option<super::cram_ahead::Decoded>,
        defer: bool,
    ) -> Result<Vec<SAMRecord>> {
        GzipCodec::takeShortMember();
        let decoded = self.source.with(|source| {
            let mut region = CRAMReferenceRegion::resume(
                source,
                self.sam.getSequenceDictionary(),
                self.fragment.take(),
            );
            region.ahead = self.ahead.as_deref_mut();
            let decoded = container.records(
                self.policy.unwrap_or(ValidationStringency::SILENT),
                &mut region,
                &mut self.cache,
                self.sam.clone(),
                ahead,
                defer.then_some(&mut self.pending),
            );
            self.fragment = Some(region.into_cache());
            decoded
        });
        Container::warn_about_short_data(self.name.as_deref());
        if let (true, Some(ahead)) = (!matches!(decoded, Ok(Ok(_))), &mut self.ahead) {
            // Probably nobody asks for the slices behind an error.
            ahead.forget_digests();
        }
        decoded?.map_err(|error| {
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
        })
    }
    // Equivalence: EQH-CRAM-RECORDS, EQH-CRAM-AHEAD
    /// Decode the container again if records are missing.
    fn restore(&mut self) -> Result<()> {
        if let Some(mut ready) = self.pending.take() {
            while let Some(record) = ready.next(&self.sam)? {
                self.records.push(Some(record));
            }
            ready.recycle();
        }
        if self.records.iter().all(Option::is_some) {
            return Ok(());
        }
        if let Some(container) = self.container.take() {
            let fragment = self.fragment.clone();
            let decoded = self.decode(&container, None, false);
            self.container = Some(container);
            if decoded.is_err() {
                // A region that could not be read has its number, but the bases of another one.
                self.fragment = fragment;
            }
            for (place, record) in self.records.iter_mut().zip(decoded?) {
                place.get_or_insert(record);
            }
        }
        Ok(())
    }

    // Equivalence: EQH-CRAM-RECORDS
    /// It may have to decode the container again, which asks the reference source again.
    pub fn advanceToAlignmentInContainer(&mut self, reference: i32, position: i32) -> Result<bool> {
        if !self.hasNext()? {
            return Ok(false);
        }
        self.restore()?;
        let mut i = 0;
        for record in self.records.iter().flatten() {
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
    /// Borrow the current record directly from the container cache.
    /// A subsequent advance may return to the same record.
    pub fn nextRecordMut(&mut self) -> Result<Option<&mut SAMRecord>> {
        if !self.hasNext()? {
            return Ok(None);
        }
        let Some(record) = &mut self.records[self.cursor] else {
            unreachable!("only records before the cursor are missing")
        };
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
    // Equivalence: EQH-CRAM-RECORDS
    /// Return an owned record. Use nextRecordMut to retain changes if the
    /// same container is revisited with advanceToAlignmentInContainer.
    pub fn nextRecord(&mut self) -> Result<Option<SAMRecord>> {
        if self.nextRecordMut()?.is_none() {
            return Ok(None);
        }
        Ok(self.records[self.cursor - 1].take())
    }
    pub fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Err(IteratorError::RuntimeException(
            "Removal of records not implemented.",
        ))
    }
    pub fn close(&mut self) {
        self.records.clear();
        self.pending = None;
        self.container = None;
        self.done = true;
        self.pending_error = None;
        self.ahead = None;
        self.stream.close();
    }
    pub fn getFirstContainerOffset(&self) -> i64 {
        self.first
    }
    pub fn assertSorted(&mut self, order: impl Into<Option<SortOrder>>) -> SamReadIterator<'_> {
        let mut checked = SamReadIterator::from_cram(self);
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
    /// Ends after an I/O or decoding error. HTSJDK's iterator would go on with
    /// the next container, as `nextRecord` does.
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
