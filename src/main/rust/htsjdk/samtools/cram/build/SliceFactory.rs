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
    r#ref::{CRAMReferenceSource, ReferenceContext as Context},
    structure::{
        CRAMCompressionRecord as Record, CRAMEncodingStrategy as Strategy, CompressionHeader, Slice,
    },
    CRAMException,
};
use super::{CRAMReferenceCache, CRAMReferenceRegion};
use crate::htsjdk::samtools::{SAMFileHeader, SAMRecord, SortOrder};
use std::{
    cell::RefCell,
    collections::HashMap,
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
        self.staged.update(current, next, count, bases)
    }
}

/// The container factory already holds its strategy in CompressionHeaderFactory.
/// Both entry points use the same staging logic without duplicating that strategy.
pub(super) struct SliceStaging<'a> {
    region: StagedRegion<'a>,
    groups: HashMap<String, i32>,
    coordinate_sorted: bool,
    max_records: i32,
    max_bases: i64,
    minimum: i32,
    counter: i64,
    records: Vec<Record>,
    // Starts stay valid when the single-entry list is resized. The last
    // entry always extends to the current end of the record vector.
    entries: Vec<SliceStagingEntry>,
}

// Keep the supplied context even for an empty entry. It can differ from
// the context later computed from the records when creating a Slice.
struct SliceStagingEntry {
    start: usize,
    reference_context: Context,
}

impl SliceStagingEntry {
    fn getReferenceContext(&self) -> &Context {
        &self.reference_context
    }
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

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.to_string())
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
            groups,
            coordinate_sorted: header.getSortOrder() == SortOrder::coordinate,
            max_records: strategy.getReadsPerSlice(),
            max_bases: strategy.getBasesPerSlice(),
            minimum: strategy.getMinimumSingleReferenceSliceSize(),
            counter,
            records: Vec::new(),
            entries: Vec::new(),
        }
    }

    pub(super) fn count(&self) -> i32 {
        self.entries.len() as i32
    }

    pub(super) fn add_entry<M, R: Deref<Target = SAMRecord>>(
        &mut self,
        current: i32,
        strategy: &Strategy<M>,
        records: impl IntoIterator<Item = io::Result<R>>,
    ) -> io::Result<i64> {
        let mut converted = Vec::new();
        // HTSJDK starts every entry at the original counter. The return value
        // includes this entry's length, but the stored counter never advances.
        let mut index = self.counter;
        self.region.with(|region| -> io::Result<()> {
            for item in records {
                let sam = item?;
                let reference = sam.getReferenceIndex().map_err(invalid)?;
                let bases = if reference == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
                    None
                } else {
                    region.fetchReferenceBases(reference).map_err(invalid)?;
                    region.getCurrentReferenceBases()
                };
                converted.push(
                    Record::fromSAMRecord(
                        &CramVersions::DEFAULT_CRAM_VERSION,
                        strategy,
                        &sam,
                        bases,
                        index,
                        &self.groups,
                    )
                    .map_err(invalid)?,
                );
                index = index.wrapping_add(1);
            }
            Ok(())
        })?;
        // ReferenceContext construction follows conversion. A failed entry
        // leaves earlier entries intact, including any updates to the cache.
        let entry = SliceStagingEntry {
            start: self.records.len(),
            reference_context: Context::new(current).map_err(cram)?,
        };
        debug_assert_eq!(entry.getReferenceContext().getReferenceContextID(), current);
        self.entries.push(entry);
        self.records.append(&mut converted);
        Ok(index)
    }

    pub(super) fn all_records(&mut self) -> io::Result<&mut [Record]> {
        if self.entries.is_empty() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Index 0 out of bounds for length 0",
            ));
        }
        Ok(&mut self.records)
    }

    pub(super) fn slices(&mut self, header: Header, offset: i64) -> io::Result<Vec<Slice>> {
        let mut result = Vec::with_capacity(self.entries.len());
        for (i, entry) in self.entries.iter().enumerate() {
            let begin = entry.start;
            let end = self
                .entries
                .get(i + 1)
                .map(|next| next.start)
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
                    region
                        .fetchReferenceBasesByAlignmentContext(&alignment)
                        .map_err(invalid)?;
                    slice.setReferenceMD5(region)
                })?;
            }
            result.push(slice);
        }
        self.records.clear();
        self.entries.clear();
        Ok(result)
    }

    pub(super) fn update(
        &self,
        current: i32,
        next: i32,
        count: i32,
        bases: i64,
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
            _ if count < self.minimum && self.entries.is_empty() => multi,
            _ => flush,
        };
        Ok(context)
    }
}
