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

//! Shared SAM writer lifecycle. A concrete sink supplies the representation,
//! and this type binds records to the header, checks or sorts them, and closes
//! the sink once. Temporary sorted runs use the BAM record wire format.
#![allow(non_snake_case)]

use super::{
    util::{
        java_order, stable_sort, ProgressLoggerInterface, SortingCollection, SortingCollectionCodec,
    },
    BAMRecord, BAMRecordCodec, SAMFileHeader, SAMFileWriter, SAMRecord,
    SAMRecordCoordinateComparator, SAMRecordError, SAMSortOrderChecker, SAMTag, SAMWriterError,
    SortOrder,
};
use std::{
    cell::RefCell,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        Arc, OnceLock,
    },
};

type Result<T> = std::result::Result<T, SAMWriterError>;
static DEFAULT_MAX_RECORDS_IN_RAM: AtomicI32 = AtomicI32::new(500_000);

/// Hooks corresponding to the abstract writer operations in HTSJDK.
pub trait SAMWriterSink {
    fn writeAlignment(&mut self, alignment: &mut SAMRecord) -> Result<()>;
    /// The caller discards this record after the write. No progress callback
    /// or external observer can inspect its output file source.
    #[doc(hidden)]
    fn write_consumed(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        self.writeAlignment(alignment)
    }
    /// Report a failure to write an earlier record that a sink with blocks in preparation has
    /// not noticed yet. The writer asks for it before it reports an error of its own.
    #[doc(hidden)]
    fn settle(&mut self) -> Result<()> {
        Ok(())
    }
    /// A sink that keeps records takes this handle instead of a copy.
    #[doc(hidden)]
    fn write_shared(&mut self, alignment: &Rc<RefCell<SAMRecord>>) -> Result<()> {
        self.writeAlignment(&mut alignment.borrow_mut())
    }
    fn writeHeader(&mut self, text: &str) -> Result<()>;
    fn writeHeaderRecord(&mut self, header: &SAMFileHeader) -> Result<()> {
        self.writeHeader(&header.getSAMString())
    }
    fn finish(&mut self) -> Result<()>;
    fn getFilename(&self) -> Option<&str>;
}

// Keep the spill codec free of attached files. Each record is passed a
// borrowed stream by SortingCollection, never stored beyond that call.
#[derive(Clone)]
struct SpillCodec {
    header: Arc<SAMFileHeader>,
    defer_payload: bool,
    mate_spill: bool,
    /// The codec has warned about a reference that is too long.
    warned: bool,
}
impl SortingCollectionCodec<SAMRecord> for SpillCodec {
    fn encode(&mut self, value: &SAMRecord, stream: &mut dyn Write) -> io::Result<()> {
        // An unchanged BAM payload follows the same checked encoder, but
        // the temporary run can accept the fixed fields as a single write.
        // Keep the general path for edited or synthesized records.
        if self.mate_spill
            || (self.defer_payload && value.getVariableBinaryRepresentation().is_some())
        {
            return BAMRecordCodec::encode_mate_spill(value, stream, &mut self.warned);
        }
        BAMRecordCodec::encode_spill(value, stream, &mut self.warned)
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<SAMRecord>> {
        BAMRecordCodec::decode_spill(stream, &self.header)
    }
}

type Compare = Box<dyn Fn(&SAMRecord, &SAMRecord) -> i32 + Send + Sync>;
struct Sorter {
    records: SortingCollection<SAMRecord, SpillCodec, Compare>,
    failure: Arc<OnceLock<SAMRecordError>>,
}
impl<C, F> SortingCollection<SAMRecord, C, F>
where
    C: SortingCollectionCodec<SAMRecord>,
    F: Fn(&SAMRecord, &SAMRecord) -> i32 + Sync,
{
    /// For callers whose checked comparator is SAMRecordQueryNameComparator.
    /// Retain the original comparator for unusual keys and for merging runs. It contradicts
    /// itself for paired records of one name that are both first and second of the pair, or
    /// neither.
    pub fn use_query_name_run_order(&mut self) {
        self.use_checked_order();
        self.set_run_order(Sorter::mate_query_keys);
    }

    /// `iterator`, which compares a record with itself when it comes into an empty merge tree, as
    /// the TreeSet of HTSJDK does. With SAMRecordQueryNameComparator this can report a malformed
    /// HI of a name that occurs once.
    #[doc(hidden)]
    pub fn query_name_iterator(
        &mut self,
    ) -> std::result::Result<
        super::util::SortingCollectionIterator<'_, SAMRecord, C, F>,
        super::util::SortingError,
    > {
        self.iterator()
    }

    /// For private BAM runs that `decode_query_spill` reads with this header. There is nothing to
    /// prepare: each collection reads and decompresses its runs ahead, and a record is decoded
    /// where it is used.
    pub fn prepare_mate_spill_reader(&mut self, _header: Arc<SAMFileHeader>) {}
}

impl Sorter {
    fn new(
        header: Arc<SAMFileHeader>,
        order: SortOrder,
        limit: i32,
        directory: &Path,
        bam_output: bool,
    ) -> Result<Self> {
        let comparator = order.getComparatorInstance();
        let failure = Arc::new(OnceLock::new());
        let saved = failure.clone();
        let compare: Compare = Box::new(move |a, b| {
            if saved.get().is_some() {
                return 0;
            }
            let result=match comparator.as_ref(){
                Some(cmp)=>cmp.compare(a,b),
                // SortOrder.unknown supplies no comparator. A Java natural
                // sort fails the first time it compares two SAM records.
                None=>Err(SAMRecordError::ClassCast(
                    "class htsjdk.samtools.SAMRecord cannot be cast to class java.lang.Comparable (htsjdk.samtools.SAMRecord is in unnamed module of loader 'app'; java.lang.Comparable is in module java.base of loader 'bootstrap')".into())),
            };
            result.unwrap_or_else(|e| {
                let _ = saved.set(e);
                0
            })
        });
        let mut records = SortingCollection::newInstanceFromPaths(
            SpillCodec {
                header,
                mate_spill: false,
                warned: false,
                defer_payload: bam_output
                    && matches!(order, SortOrder::coordinate | SortOrder::queryname),
            },
            compare,
            limit,
            [directory],
        )?;
        // Records without such keys can have an order that contradicts itself.
        records.use_checked_order();
        if order == SortOrder::coordinate {
            records.set_run_order(Self::sort_keys);
        } else if order == SortOrder::queryname {
            records.set_run_order(Self::query_keys);
        }
        records.encode_in_pool(BAMRecordCodec::encode_ahead);
        Ok(Self { records, failure })
    }
    // Equivalence: EQH-SORT-KEYS
    // Sort compact keys instead of repeatedly moving entire SAM records.
    // Header binding has resolved both reference indices. The checked
    // comparator remains authoritative for exceptional or non-ASCII keys.
    fn coordinate_key(r: &SAMRecord) -> Option<(u64, &[u8])> {
        let (Ok(reference), Some(name)) = (r.getReferenceIndex(), r.ascii_sort_name()) else {
            return None;
        };
        if reference < -1
            || r.getAlignmentStart() < 0
            || r.getHeader().is_none()
            || r.getMateReferenceIndex().is_err()
        {
            return None;
        }
        // Unplaced reads sort last and compare equal by position.
        let start = if reference == -1 {
            0
        } else {
            r.getAlignmentStart()
        };
        let pos = (u64::from(reference as u32) << 32)
            | ((start as u64) << 1)
            | u64::from(r.getReadNegativeStrandFlag());
        Some((pos, name))
    }
    // Equivalence: EQH-SORT-KEYS
    fn coordinate_tie(l: &SAMRecord, r: &SAMRecord) -> std::cmp::Ordering {
        l.getFlags()
            .cmp(&r.getFlags())
            .then_with(|| l.getMappingQuality().cmp(&r.getMappingQuality()))
            .then_with(|| {
                l.getMateReferenceIndex()
                    .ok()
                    .cmp(&r.getMateReferenceIndex().ok())
            })
            .then_with(|| l.getMateAlignmentStart().cmp(&r.getMateAlignmentStart()))
            .then_with(|| l.getInferredInsertSize().cmp(&r.getInferredInsertSize()))
    }

    // Equivalence: EQH-SORT-KEYS
    fn sort_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        if rows.len() < 128 {
            return None;
        }
        let mut keys = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            let (pos, name) = Self::coordinate_key(r)?;
            keys.push((pos, name, i));
        }
        type Key<'a> = (u64, &'a [u8], usize);
        let compare = |a: &Key, b: &Key| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(b.1))
                .then_with(|| Self::coordinate_tie(&rows[a.2], &rows[b.2]))
        };
        // The low bit is the strand. A coordinate-sorted file may still have
        // arbitrary order within each position.
        let ties = if keys.is_sorted_by_key(|key| key.0 >> 1) {
            let mut ties = false;
            for group in keys.chunk_by_mut(|a, b| a.0 >> 1 == b.0 >> 1) {
                ties |= group.len() > 1 && stable_sort(group, compare);
            }
            ties
        } else {
            stable_sort(&mut keys, compare)
        };
        let equal = |a: &Key, b: &Key| compare(a, b).is_eq();
        Some(java_order(&keys, ties, |key| key.2, equal))
    }

    // Equivalence: EQH-SORT-KEYS
    // Most position comparisons do not reach the name. Keep only position
    // and row index in the merge scratch, then use the exact same tie key.
    fn mate_coordinate_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        if rows.len() < 8192 {
            return Self::sort_keys(rows);
        }
        let mut keys = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            let (pos, _) = Self::coordinate_key(r)?;
            keys.push((pos, i));
        }
        let compare = |a: &(u64, usize), b: &(u64, usize)| {
            a.0.cmp(&b.0).then_with(|| {
                let (l, r) = (&rows[a.1], &rows[b.1]);
                l.getReadName()
                    .cmp(&r.getReadName())
                    .then_with(|| Self::coordinate_tie(l, r))
            })
        };
        let ties = stable_sort(&mut keys, compare);
        let equal = |a: &(u64, usize), b: &(u64, usize)| compare(a, b).is_eq();
        Some(java_order(&keys, ties, |key| key.1, equal))
    }

    // Use the same flag precedence as SAMRecordQueryNameComparator. Unknown
    // pair designations do not define a total order and need its checked path.
    fn query_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        Self::query_order(rows, false)
    }
    fn mate_query_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        Self::query_order(
            rows,
            rows.len() >= 8192 && u32::try_from(rows.len()).is_ok(),
        )
    }
    // Equivalence: EQH-SORT-KEYS
    fn query_order(rows: &[SAMRecord], compact: bool) -> Option<Vec<usize>> {
        if rows.len() < 128 {
            return None;
        }
        let mut keys = Vec::with_capacity(rows.len());
        for (index, row) in rows.iter().enumerate() {
            let name = row.ascii_sort_name()?;
            let pair = if row.getReadPairedFlag() {
                match (row.getFirstOfPairFlag(), row.getSecondOfPairFlag()) {
                    (Ok(true), Ok(false)) => 0u8,
                    (Ok(false), Ok(true)) => 1,
                    _ => return None,
                }
            } else {
                2
            };
            let flag = (pair << 3)
                | (u8::from(row.getReadNegativeStrandFlag()) << 2)
                | (u8::from(row.isSecondaryAlignment()) << 1)
                | u8::from(row.getSupplementaryAlignmentFlag());
            keys.push((name, flag, index));
        }
        // Only touch HI on a tie. If it cannot be read, discard the permutation and
        // replay the original comparator. A record reports tags that cannot be decoded
        // only once, and that report belongs to the comparator.
        let failed = AtomicBool::new(false);
        let hi = |i: usize| {
            let row = &rows[i];
            if !row.hasPendingTagError() {
                if let Ok(value) = row.getIntegerAttribute(SAMTag::HI) {
                    return value;
                }
            }
            failed.store(true, Ordering::Relaxed);
            None
        };
        let compare = |a: &(&[u8], u8, usize), b: &(&[u8], u8, usize)| {
            a.0.cmp(b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| hi(a.2).cmp(&hi(b.2)))
        };
        if compact {
            // All names were checked as ASCII. Dropping the common prefix
            // therefore preserves the Java UTF-16 comparison. Zero padding
            // can only turn a difference into a tie. Compare the complete
            // original key on every tie, including short names and NULs.
            let first = keys[0].0;
            let mut common = first.len();
            for &(other, _, _) in &keys[1..] {
                common = common.min(other.len());
                if first[..common] != other[..common] {
                    common = first[..common]
                        .iter()
                        .zip(other)
                        .take_while(|(a, b)| a == b)
                        .count();
                }
            }
            let mut prefixes = Vec::with_capacity(keys.len());
            for &(name, _, index) in &keys {
                let suffix = &name[common..];
                let mut prefix = [0u8; 12];
                let len = suffix.len().min(prefix.len());
                prefix[..len].copy_from_slice(&suffix[..len]);
                prefixes.push((prefix, index as u32));
            }
            let compare = |a: &([u8; 12], u32), b: &([u8; 12], u32)| {
                a.0.cmp(&b.0)
                    .then_with(|| compare(&keys[a.1 as usize], &keys[b.1 as usize]))
            };
            let ties = stable_sort(&mut prefixes, compare);
            let order = java_order(
                &prefixes,
                ties,
                |prefix| prefix.1 as usize,
                |a, b| compare(a, b).is_eq(),
            );
            return (!failed.into_inner()).then_some(order);
        }
        let ties = stable_sort(&mut keys, compare);
        let order = java_order(&keys, ties, |key| key.2, |a, b| compare(a, b).is_eq());
        (!failed.into_inner()).then_some(order)
    }
    fn check(failure: &OnceLock<SAMRecordError>) -> Result<()> {
        if let Some(error) = failure.get() {
            return Err(error.clone().into());
        }
        Ok(())
    }
    fn add(&mut self, record: SAMRecord) -> Result<()> {
        Self::check(&self.failure)?;
        self.records
            .addChecked(record, || Self::check(&self.failure))
    }
    fn drain(
        &mut self,
        sink: &mut impl SAMWriterSink,
        progress: &mut Option<Box<dyn ProgressLoggerInterface + Send>>,
    ) -> Result<()> {
        Self::check(&self.failure)?;
        self.records
            .doneAddingChecked(|| Self::check(&self.failure))?;
        let iter = self.records.iterator();
        Self::check(&self.failure)?;
        for item in iter? {
            Self::check(&self.failure)?;
            let mut record = item?;
            if let Some(logger) = progress.as_mut() {
                sink.writeAlignment(&mut record)?;
                logger.record(&record)?;
            } else {
                sink.write_consumed(&mut record)?;
            }
        }
        Ok(())
    }
}

pub struct SAMFileWriterImpl<S = ()> {
    sink: S,
    bam_output: bool,
    limit: i32,
    order: Option<SortOrder>,
    header: Option<Arc<SAMFileHeader>>,
    sorter: Option<Sorter>,
    directory: PathBuf,
    progress: Option<Box<dyn ProgressLoggerInterface + Send>>,
    closed: bool,
    presorted: bool,
    checker: Option<SAMSortOrderChecker>,
    previous_position: Option<(i32, i32)>,
    last_reference: Option<(String, i32)>,
}

impl SAMFileWriterImpl {
    /// The new value applies to writers constructed after this call.
    pub fn setDefaultMaxRecordsInRam(maxRecordsInRam: i32) {
        DEFAULT_MAX_RECORDS_IN_RAM.store(maxRecordsInRam, Ordering::Relaxed);
    }
    pub fn getDefaultMaxRecordsInRam() -> i32 {
        DEFAULT_MAX_RECORDS_IN_RAM.load(Ordering::Relaxed)
    }
}

impl<S: SAMWriterSink> SAMFileWriterImpl<S> {
    pub(super) fn with_bam_sink(sink: S) -> Self {
        Self {
            bam_output: true,
            ..Self::withSink(sink)
        }
    }
    pub fn withSink(sink: S) -> Self {
        Self {
            sink,
            bam_output: false,
            limit: SAMFileWriterImpl::getDefaultMaxRecordsInRam(),
            order: None,
            header: None,
            sorter: None,
            directory: std::env::temp_dir(),
            progress: None,
            closed: false,
            presorted: false,
            checker: None,
            previous_position: None,
            last_reference: None,
        }
    }
    pub fn getWriter(&mut self) -> &mut S {
        &mut self.sink
    }
    pub fn getFilename(&self) -> Option<&str> {
        self.sink.getFilename()
    }
    pub fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.header.as_deref()
    }
    pub fn getSharedHeader(&self) -> Option<Arc<SAMFileHeader>> {
        self.header.clone()
    }
    pub fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        self.progress = progress;
    }
    pub fn setSortOrder(
        &mut self,
        order: impl Into<Option<SortOrder>>,
        presorted: bool,
    ) -> Result<()> {
        if self.header.is_some() {
            return Err(SAMRecordError::IllegalState(format!(
                "Cannot call SAMFileWriterImpl.setSortOrder after setHeader for {}",
                self.getFilename().unwrap_or("null")
            ))
            .into());
        }
        self.order = order.into();
        self.presorted = presorted;
        self.setSortOrderChecking(self.checker.is_some())
    }
    pub fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        let enabled = check
            && self.presorted
            && !matches!(self.order, Some(SortOrder::unsorted | SortOrder::unknown));
        self.previous_position = None;
        self.checker = enabled.then(|| SAMSortOrderChecker::new(self.order));
        Ok(())
    }
    pub fn getSortOrder(&self) -> Option<SortOrder> {
        self.order
    }
    pub fn setMaxRecordsInRam(&mut self, n: i32) -> Result<()> {
        if self.header.is_some() {
            return Err(SAMRecordError::IllegalState(
                "setMaxRecordsInRam must be called before setHeader()".into(),
            )
            .into());
        }
        self.limit = n;
        Ok(())
    }
    pub fn getMaxRecordsInRam(&self) -> i32 {
        self.limit
    }
    pub fn setTempDirectory(&mut self, directory: Option<&Path>) {
        if let Some(path) = directory {
            self.directory = path.to_path_buf();
        }
    }
    pub fn getTempDirectory(&self) -> &Path {
        &self.directory
    }

    /// The writer owns its header, sets SO before writing it, and shares that
    /// exact instance with all submitted records.
    pub fn setHeader(&mut self, header: impl Into<Option<SAMFileHeader>>) -> Result<()> {
        let mut header = header.into().ok_or_else(|| {
            SAMRecordError::IllegalArgument(
                "A non-null SAMFileHeader is required for a writer".into(),
            )
        })?;
        let order = self.order.unwrap_or(SortOrder::unsorted);
        header.setSortOrder(order);
        self.install(Arc::new(header), order)
    }
    /// Reuse an immutable shared header when its SO field is already correct.
    /// Otherwise use HTSJDK header cloning before changing the field.
    pub fn setSharedHeader(&mut self, mut header: Arc<SAMFileHeader>) -> Result<()> {
        let order = self.order.unwrap_or(SortOrder::unsorted);
        if header.getAttribute(SAMFileHeader::SORT_ORDER_TAG) != Some(order.name()) {
            if let Some(h) = Arc::get_mut(&mut header) {
                h.setSortOrder(order);
            } else {
                return self.setHeader(header.tryClone()?);
            }
        }
        self.install(header, order)
    }
    fn install(&mut self, header: Arc<SAMFileHeader>, order: SortOrder) -> Result<()> {
        // install can fail after the new header has become visible.
        self.last_reference = None;
        self.header = Some(header.clone());
        self.order = Some(order);
        self.sink.writeHeaderRecord(&header)?;
        if self.presorted {
            if order == SortOrder::unsorted {
                self.presorted = false;
            }
            self.setSortOrderChecking(true)?;
        } else if order != SortOrder::unsorted {
            self.sorter = Some(Sorter::new(
                header,
                order,
                self.limit,
                &self.directory,
                self.bam_output,
            )?);
        }
        Ok(())
    }
    /// Opt in only for a private coordinate sort after mate correction.
    /// Preserve ordinary sort and spill behavior for all other writers.
    pub fn prepare_mate_spills(&mut self) {
        if !self.bam_output || self.order != Some(SortOrder::coordinate) {
            return;
        }
        if let Some(sorter) = &mut self.sorter {
            sorter.records.spill_codec_mut().mate_spill = true;
            sorter.records.set_run_order(Sorter::mate_coordinate_keys);
        }
    }

    fn prepare_alignment(&mut self, alignment: &mut SAMRecord) -> Result<bool> {
        let direct = self.bind_alignment(alignment);
        if direct.is_err() {
            self.sink.settle()?;
        }
        direct
    }
    // Equivalence: EQH-WRITER-ORDER
    /// Attach the header and check the order. Return whether to write the record directly.
    fn bind_alignment(&mut self, alignment: &mut SAMRecord) -> Result<bool> {
        // Consecutive presorted records usually refer to the same sequence.
        // Cache only successful lookups in this writer's current dictionary.
        // install clears the cache, even when writing the new header fails.
        if let (Some(SortOrder::coordinate), Some(header)) = (self.order, self.header.as_ref()) {
            alignment.bind_writer_header(header, &mut self.last_reference)?;
            if !self.presorted {
                return Ok(false);
            }
        } else {
            alignment.setHeaderStrict(self.header.clone())?;
        }
        let order=self.order.ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.SAMFileHeader$SortOrder.equals(Object)\" because \"this.sortOrder\" is null".into()))?;
        if order != SortOrder::unsorted && !self.presorted {
            return Ok(false);
        }
        if order != SortOrder::unsorted {
            if let Some(checker) = self.checker.as_mut() {
                // After strict header binding both indices are resolved. Only
                // the reference and start matter for coordinate file order.
                // A failed header write can leave a headerless predecessor
                // in the checker. Preserve that comparison and its error.
                let sorted = if order == SortOrder::coordinate
                    && self.header.is_some()
                    && checker.getPreviousRecord().is_none()
                {
                    let pos = (
                        alignment.getReferenceIndex()?,
                        alignment.getAlignmentStart(),
                    );
                    self.previous_position.replace(pos).is_none_or(|prev| {
                        SAMRecordCoordinateComparator::compare_positions(prev, pos) <= 0
                    })
                } else {
                    checker.isSorted(alignment.clone())?
                };
                if !sorted {
                    // Both paths update the predecessor even on failure, so
                    // the original diagnostic contains the current key twice.
                    let key = checker
                        .getSortKey(alignment)?
                        .unwrap_or_else(|| "null".into());
                    let file = self.sink.getFilename().unwrap_or("null");
                    return Err(SAMRecordError::IllegalArgument(format!("Alignments added out of order in SAMFileWriterImpl.addAlignment for {file}. Sort order is {order}. Offending records are at [{key}] and [{key}]")).into());
                }
            }
        }
        Ok(true)
    }
    fn enqueue(&mut self, record: SAMRecord) -> Result<()> {
        self.sorter.as_mut().ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.util.SortingCollection.add(Object)\" because \"this.alignmentSorter\" is null".into()))?.add(record)
    }
    pub fn addAlignment(&mut self, mut alignment: SAMRecord) -> Result<()> {
        if self.prepare_alignment(&mut alignment)? {
            self.sink.write_consumed(&mut alignment)
        } else {
            self.enqueue(alignment)
        }
    }
    /// Write a record of a batch whose owner clears it after the writer has returned. Its file
    /// source is not updated.
    pub fn add_for_recycling(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        if self.prepare_alignment(alignment)? {
            self.sink.write_consumed(alignment)
        } else {
            self.enqueue(alignment.clone())
        }
    }
    /// Preserve header rebinding on the caller's record. A retained alignment
    /// is copied because the caller may reuse it after this call.
    pub fn addAlignmentMut(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        if self.prepare_alignment(alignment)? {
            self.sink.writeAlignment(alignment)
        } else {
            self.enqueue(alignment.clone())
        }
    }
    pub(super) fn add_shared(&mut self, alignment: &Rc<RefCell<SAMRecord>>) -> Result<()> {
        let direct = self.prepare_alignment(&mut alignment.borrow_mut())?;
        if direct {
            self.sink.write_shared(alignment)
        } else {
            let copy = alignment.borrow().clone();
            self.enqueue(copy)
        }
    }
    pub fn addBAMAlignment(&mut self, alignment: BAMRecord) -> Result<()> {
        self.addAlignment(alignment.intoSAMRecord()?)
    }
    /// Low-level operations bypass header rebinding, order checks and sorting.
    pub fn writeAlignment(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        self.sink.writeAlignment(alignment)
    }
    pub fn writeHeader(&mut self, text: &str) -> Result<()> {
        self.sink.writeHeader(text)
    }
    pub fn writeHeaderRecord(&mut self, header: &SAMFileHeader) -> Result<()> {
        self.sink.writeHeaderRecord(header)
    }
    pub fn finish(&mut self) -> Result<()> {
        self.sink.finish()
    }
    pub fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        if let Some(sorter) = self.sorter.as_mut() {
            let result = sorter.drain(&mut self.sink, &mut self.progress);
            sorter.records.cleanup();
            if result.is_err() {
                self.sink.settle()?;
            }
            result?;
        }
        self.finish()
    }
}

impl<S: SAMWriterSink> SAMFileWriter for SAMFileWriterImpl<S> {
    fn addAlignment(&mut self, alignment: SAMRecord) -> Result<()> {
        Self::addAlignment(self, alignment)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        Self::getFileHeader(self)
    }
    fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        Self::setProgressLogger(self, progress);
    }
    fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        Self::setSortOrderChecking(self, check)
    }
    fn settle(&mut self) -> Result<()> {
        self.sink.settle()
    }
    fn close(&mut self) -> Result<()> {
        Self::close(self)
    }
}

#[cfg(test)]
#[test]
fn the_cached_lookup_and_position_agree_with_the_checker() {
    let mut header = SAMFileHeader::new();
    for name in ["a", "b", "c"] {
        let sequence = super::SAMSequenceRecord::new(name, 1000).unwrap();
        header.addSequence(sequence).unwrap();
    }
    let header = Arc::new(header);
    let mut state = 9u32;
    let mut random = |n: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) % n
    };
    let (mut last, mut previous) = (None, None);
    let mut checker = SAMSortOrderChecker::new(Some(SortOrder::coordinate));
    let (mut sorted, mut failed) = (0, 0);
    for _ in 0..5000 {
        // A name that is not in the dictionary fails in both forms.
        let names = ["a", "a", "a", "b", "b", "c", "*", "x"];
        let mut fast = SAMRecord::new(None);
        fast.setReadName("q");
        let name = names[random(8) as usize];
        fast.setReferenceName(name).unwrap();
        let mate = [name, names[random(8) as usize]][random(2) as usize];
        fast.setMateReferenceName(mate).unwrap();
        fast.setAlignmentStart([random(5) as i32, i32::MAX, -7][random(20).min(2) as usize]);
        let mut plain = fast.clone();
        let results = [
            fast.bind_writer_header(&header, &mut last),
            plain.setHeaderStrict(Arc::clone(&header)),
        ]
        .map(|result| result.map_err(|e| e.to_string()));
        assert_eq!(results[0], results[1]);
        if results[0].is_err() {
            failed += 1;
            assert!(fast.getHeader().is_none() && plain.getHeader().is_none());
            continue;
        }
        let place = |r: &SAMRecord| {
            let mate = r.getMateReferenceIndex().unwrap();
            (r.getReferenceIndex().unwrap(), mate)
        };
        assert_eq!(place(&fast), place(&plain));
        let position = (place(&fast).0, fast.getAlignmentStart());
        let order = previous
            .replace(position)
            .is_none_or(|p| SAMRecordCoordinateComparator::compare_positions(p, position) <= 0);
        sorted += usize::from(order);
        assert_eq!(order, checker.isSorted(plain).unwrap());
    }
    assert!(sorted > 100 && failed > 100);
}

#[cfg(test)]
mod deferred_hit_tests {
    use super::{BAMRecord, SAMRecord, Sorter};
    use crate::htsjdk::samtools::SAMTag;

    fn record(name: u8, tags: &[u8]) -> SAMRecord {
        let mut body = vec![name, 0, 0x10, 38];
        body.extend_from_slice(tags);
        BAMRecord::new(None, -1, 0, 2, 0, 4680, 0, 4, 1, -1, 0, 0, body)
            .unwrap()
            .intoReaderRecord()
            .unwrap()
    }

    #[test]
    fn query_projection_leaves_the_first_tag_error_for_checked_sort() {
        // An unterminated string anywhere in the tag block can fail a
        // deferred HI lookup, even if that string has a different tag.
        for n in [128, 8193] {
            for tag in [b"HIZx", b"XYZx"] {
                let mut rows: Vec<_> = (1..n).map(|_| record(b'1', b"")).collect();
                rows.push(record(b'1', tag));
                assert!(Sorter::query_keys(&rows).is_none());
                let last = rows.last().unwrap();
                let error = last.getIntegerAttribute(SAMTag::HI).unwrap_err();
                assert_eq!(error.className(), "htsjdk.samtools.SAMFormatException");
                assert_eq!(
                    error.getMessage(),
                    "Null-terminated string tag value is not null terminated."
                );
                assert_eq!(last.getIntegerAttribute(SAMTag::HI).unwrap(), None);
            }
        }
    }

    #[test]
    fn a_unique_name_does_not_consume_a_deferred_error() {
        for n in [128, 8193] {
            let mut rows: Vec<_> = (1..n).map(|_| record(b'1', b"")).collect();
            rows.push(record(b'2', b"HIZx"));
            assert!(Sorter::query_keys(&rows).is_some());
            let last = rows.last().unwrap();
            assert!(last.getIntegerAttribute(SAMTag::HI).is_err());
            assert_eq!(last.getIntegerAttribute(SAMTag::HI).unwrap(), None);
        }
    }
}
