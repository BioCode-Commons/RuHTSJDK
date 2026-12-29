/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Stage CRAM records until the complete set of slices for a compression
//! header is known. Record edits made while creating that header are visible
//! when the individual slices are serialized.
#![allow(non_snake_case)]

use super::super::{
    common::CramVersions,
    r#ref::{CRAMReferenceSource, ReferenceBases, ReferenceContext as Context},
    structure::{
        AlignmentContext, CRAMCompressionRecord as Record, CRAMConversionError,
        CRAMEncodingStrategy as Strategy, CompressionHeader, Slice,
    },
    CRAMException,
};
use super::{cram_reference_region::Answer, CRAMReferenceCache, CRAMReferenceRegion};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{SAMFileHeader, SAMRecord, SortOrder};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    io::{self, ErrorKind},
    ops::Deref,
    rc::Rc,
    sync::Arc,
};

type Header = Rc<RefCell<CompressionHeader>>;

/// A single staged slice exposes its own resizable list. For multiple
/// slices HTSJDK builds a fresh list whose elements still refer to the
/// staged records. Reordering or removing these references is local.
pub enum SliceRecordList<'a> {
    Single(&'a mut Vec<Record>),
    Multiple(Vec<&'a mut Record>),
}

pub struct SliceFactory<'a, M = ()> {
    strategy: Strategy<M>,
    staged: SliceStaging<'a>,
}

impl<'a, M> SliceFactory<'a, M> {
    pub fn new(
        strategy: Strategy<M>,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a SAMFileHeader,
        counter: i64,
    ) -> Self {
        let staged = SliceStaging::new(&strategy, source, header, counter);
        Self { strategy, staged }
    }

    pub fn getEncodingStrategy(&self) -> &Strategy<M> {
        &self.strategy
    }

    /// The size limits and sort order were captured when the factory was
    /// created. Record conversion uses the current tag settings.
    pub fn getEncodingStrategyMut(&mut self) -> &mut Strategy<M> {
        &mut self.strategy
    }

    pub fn createNewSliceEntry(&mut self, current: i32, records: &[SAMRecord]) -> io::Result<i64> {
        self.staged
            .add_entry(current, &self.strategy, records.iter().map(Ok))
    }

    /// The returned view addresses the staged records themselves. Changes to
    /// substitution codes and tag dictionary indices survive until createSlices.
    /// Use getCRAMRecordsForAllSlicesList for structural list edits.
    pub fn getCRAMRecordsForAllSlices(&mut self) -> io::Result<&mut [Record]> {
        self.staged.all_records()
    }

    pub fn getCRAMRecordsForAllSlicesList(&mut self) -> io::Result<SliceRecordList<'_>> {
        if self.staged.count() == 1 {
            Ok(SliceRecordList::Single(&mut self.staged.records))
        } else {
            Ok(SliceRecordList::Multiple(
                self.staged.all_records()?.iter_mut().collect(),
            ))
        }
    }

    pub fn getNumberOfSliceEntries(&self) -> i32 {
        self.staged.count()
    }

    pub fn createSlices(&mut self, header: Header, offset: i64) -> io::Result<Vec<Slice>> {
        self.staged.slices(header, offset)
    }

    pub fn getUpdatedReferenceContext(
        &self,
        current: i32,
        next: i32,
        count: i32,
        bases: i64,
    ) -> io::Result<i32> {
        let first = self.staged.count() == 0;
        self.staged.update(current, next, count, bases, first)
    }
}

/// The requests that a pool has made for the records of a container.
pub(super) struct Asked {
    /// The state of the region before them.
    before: CRAMReferenceCache,
    /// In the order of the requests, which is that of the factory.
    answers: Vec<Answer>,
}

/// The container factory already holds its strategy in CompressionHeaderFactory.
/// Both entry points use the same staging logic without duplicating that strategy.
pub(super) struct SliceStaging<'a> {
    region: StagedRegion<'a>,
    groups: Arc<HashMap<String, i32>>,
    coordinate_sorted: bool,
    max_records: i32,
    max_bases: i64,
    minimum: i32,
    counter: i64,
    /// What a pool has asked before. These requests do not go to the source again, since it can
    /// answer in another way, and give a warning each time.
    known: VecDeque<Answer>,
    /// Whether the container has a record for which the source has given a piece of a sequence.
    pub(super) pieces: bool,
    records: Vec<Record>,
    // Starts stay valid when the single-entry list is resized. The last
    // entry always extends to the current end of the record vector.
    starts: Vec<usize>,
}

/// A factory-created writer can own both its source and its header. Keep
/// the cache independently of the short borrows used during conversion.
enum StagedRegion<'a> {
    Borrowed(CRAMReferenceRegion<'a>),
    Owned {
        source: Box<dyn CRAMReferenceSource + 'a>,
        header: Arc<SAMFileHeader>,
        cache: Option<CRAMReferenceCache>,
    },
}
impl StagedRegion<'_> {
    fn with<T>(&mut self, operation: impl FnOnce(&mut CRAMReferenceRegion<'_>) -> T) -> T {
        match self {
            Self::Borrowed(region) => operation(region),
            Self::Owned {
                source,
                header,
                cache,
            } => {
                let mut region = CRAMReferenceRegion::resume(
                    source.as_mut(),
                    header.getSequenceDictionary(),
                    cache.take(),
                );
                let result = operation(&mut region);
                *cache = Some(region.into_cache());
                result
            }
        }
    }
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}

pub(super) fn convert<M>(
    strategy: &Strategy<M>,
    groups: &HashMap<String, i32>,
    record: &SAMRecord,
    bases: Option<&[u8]>,
    index: i64,
) -> io::Result<Record> {
    let version = &CramVersions::DEFAULT_CRAM_VERSION;
    let record = Record::fromSAMRecord(version, strategy, record, bases, index, groups);
    converted_record(record)
}

fn converted_record(record: Result<Record, CRAMConversionError>) -> io::Result<Record> {
    record.map_err(|error| match error {
        CRAMConversionError::Record(e) => io::Error::new(ErrorKind::InvalidData, e),
        CRAMConversionError::Thrown(e) => io::Error::new(ErrorKind::InvalidData, e),
        CRAMConversionError::Message(text) => invalid(text),
    })
}

fn cram(error: CRAMException) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}

impl<'a> SliceStaging<'a> {
    pub(super) fn new<M>(
        strategy: &Strategy<M>,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a SAMFileHeader,
        counter: i64,
    ) -> Self {
        let region = StagedRegion::Borrowed(CRAMReferenceRegion::new(
            source,
            header.getSequenceDictionary(),
        ));
        Self::from_region(strategy, header, counter, region)
    }

    pub(super) fn owned<M>(
        strategy: &Strategy<M>,
        source: Box<dyn CRAMReferenceSource + 'a>,
        header: &Arc<SAMFileHeader>,
    ) -> Self {
        let region = StagedRegion::Owned {
            source,
            header: header.clone(),
            cache: None,
        };
        Self::from_region(strategy, header, 0, region)
    }
    fn from_region<M>(
        strategy: &Strategy<M>,
        header: &SAMFileHeader,
        counter: i64,
        region: StagedRegion<'a>,
    ) -> Self {
        let groups = header
            .getReadGroups()
            .iter()
            .enumerate()
            .filter_map(|(i, g)| g.getId().map(|id| (id.to_owned(), i as i32)))
            .collect();
        Self {
            region,
            groups: Arc::new(groups),
            coordinate_sorted: header.getSortOrder() == SortOrder::coordinate,
            max_records: strategy.getReadsPerSlice(),
            max_bases: strategy.getBasesPerSlice(),
            minimum: strategy.getMinimumSingleReferenceSliceSize(),
            counter,
            known: VecDeque::new(),
            pieces: false,
            records: Vec::new(),
            starts: Vec::new(),
        }
    }

    pub(super) fn count(&self) -> i32 {
        self.starts.len() as i32
    }

    // Equivalence: EQH-CRAM-PIECES, EQH-CRAM-STAGING
    pub(super) fn add_entry<M, R: Deref<Target = SAMRecord>>(
        &mut self,
        current: i32,
        strategy: &Strategy<M>,
        records: impl IntoIterator<Item = io::Result<R>>,
    ) -> io::Result<i64> {
        // Append directly to the storage kept by the factory. Only the
        // prefix belongs to successfully staged entries until commit.
        let begin = self.records.len();
        let records = records.into_iter();
        self.records.reserve(records.size_hint().0);
        // HTSJDK starts every entry at the original counter. The return value
        // includes this entry's length, but the stored counter never advances.
        let mut index = self.counter;
        // An error ends the container, and then nobody needs the other answers.
        let mut known = std::mem::take(&mut self.known);
        self.pieces &= !self.starts.is_empty();
        let result = self.region.with(|region| -> io::Result<()> {
            for item in records {
                let sam = item?;
                let reference = sam.getReferenceIndex().map_err(invalid)?;
                let placed = reference != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX;
                let window = match placed && known.is_empty() {
                    true => region.record_bases(reference, &sam),
                    false => None,
                };
                let record = if !placed {
                    convert(strategy, &self.groups, &sam, None, index)?
                } else if let Some(window) = window {
                    self.pieces = true;
                    converted_record(Record::from_window(
                        &CramVersions::DEFAULT_CRAM_VERSION,
                        strategy,
                        &sam,
                        Some(&window),
                        index,
                        &self.groups,
                        1,
                    ))?
                } else {
                    region.repeat(reference, &mut known)?;
                    convert(
                        strategy,
                        &self.groups,
                        &sam,
                        region.getCurrentReferenceBases(),
                        index,
                    )?
                };
                self.records.push(record);
                index = index.wrapping_add(1);
            }
            // Validate the context after the last conversion, as before.
            Context::new(current).map_err(cram)?;
            Ok(())
        });
        if let Err(error) = result {
            // Keep the reference cache updates but discard this entry.
            self.records.truncate(begin);
            return Err(error);
        }
        self.known = known;
        self.starts.push(begin);
        Ok(index)
    }

    pub(super) fn all_records(&mut self) -> io::Result<&mut [Record]> {
        if self.starts.is_empty() {
            return Err(thrown::array_index(
                ErrorKind::InvalidInput,
                "Index 0 out of bounds for length 0",
            ));
        }
        Ok(&mut self.records)
    }

    pub(super) fn slices(&mut self, header: Header, offset: i64) -> io::Result<Vec<Slice>> {
        let mut result = Vec::with_capacity(self.starts.len());
        let mut known = std::mem::take(&mut self.known);
        for (i, &begin) in self.starts.iter().enumerate() {
            let end = self
                .starts
                .get(i + 1)
                .copied()
                .unwrap_or(self.records.len());
            let mut slice = Slice::new(
                &mut self.records[begin..end],
                header.clone(),
                offset,
                self.counter,
            )?;
            let alignment = slice.getAlignmentContext();
            if alignment.getReferenceContext().isMappedSingleRef() {
                self.region.with(|region| {
                    region.repeat_piece(&alignment, &mut known)?;
                    slice.setReferenceMD5(region)
                })?;
            }
            result.push(slice);
        }
        debug_assert!(known.is_empty(), "the pool has made another request");
        self.records.clear();
        self.starts.clear();
        Ok(result)
    }

    // Equivalence: EQH-CRAM-POOL
    /// Before the first request of a pool for the records of a container.
    pub(super) fn begin_requests(&mut self) -> Asked {
        Asked {
            before: self.region.with(|region| region.cache()),
            answers: Vec::new(),
        }
    }
    /// The request of `add_entry` for a record. None if the factory has to make the container.
    pub(super) fn sequence(&mut self, reference: i32, asked: &mut Asked) -> Option<ReferenceBases> {
        let answers = &mut asked.answers;
        self.region.with(|region| region.ask(reference, answers))
    }
    /// The request of `slices` for a slice. None if the factory has to make the container.
    pub(super) fn piece(
        &mut self,
        alignment: &AlignmentContext,
        asked: &mut Asked,
    ) -> Option<ReferenceBases> {
        let answers = &mut asked.answers;
        self.region
            .with(|region| region.ask_piece(alignment, answers))
    }
    // Equivalence: EQH-CRAM-POOL
    /// Go back to the state before these requests. The factory makes them again and gets the same
    /// answers. The result is the state for `go_on`.
    pub(super) fn repeat(&mut self, asked: Asked) -> CRAMReferenceCache {
        self.known = asked.answers.into();
        self.region.with(|region| {
            let ahead = region.cache();
            region.set_cache(asked.before);
            ahead
        })
    }
    pub(super) fn go_on(&mut self, ahead: CRAMReferenceCache) {
        self.region.with(|region| region.set_cache(ahead));
    }

    pub(super) fn groups(&self) -> Arc<HashMap<String, i32>> {
        self.groups.clone()
    }

    /// `first` tells whether the container has no slice yet.
    pub(super) fn update(
        &self,
        current: i32,
        next: i32,
        count: i32,
        bases: i64,
        first: bool,
    ) -> io::Result<i32> {
        let full = count >= self.max_records || bases >= self.max_bases;
        let flush = Context::UNINITIALIZED_REFERENCE_ID;
        let multi = Context::MULTIPLE_REFERENCE_ID;
        let context = match current {
            Context::UNINITIALIZED_REFERENCE_ID => {
                if count != 0 {
                    return Err(cram(CRAMException::withMessage(
                        "Reference context should have been initialized if records have previously been processed"
                    )));
                }
                next
            }
            Context::UNMAPPED_UNPLACED_ID => {
                if next != current && self.coordinate_sorted {
                    return Err(cram(CRAMException::withMessage(
                        "Invalid coord-sorted input - unmapped records must be last",
                    )));
                }
                if full {
                    flush
                } else if next == current {
                    current
                } else {
                    multi
                }
            }
            Context::MULTIPLE_REFERENCE_ID => {
                // For sorted multi-reference input only the minimum threshold
                // applies, even after the configured base limit is reached.
                let emit = if self.coordinate_sorted {
                    count >= self.minimum
                } else {
                    full
                };
                if emit {
                    flush
                } else {
                    multi
                }
            }
            _ if next == current => {
                if full {
                    flush
                } else {
                    next
                }
            }
            _ if count < self.minimum && first => multi,
            _ => flush,
        };
        Ok(context)
    }
}
