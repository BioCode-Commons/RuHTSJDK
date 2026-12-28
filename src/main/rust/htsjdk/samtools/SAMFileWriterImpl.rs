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
    util::{ProgressLoggerInterface, SortingCollection, SortingCollectionCodec},
    BAMRecord, BAMRecordCodec, SAMFileHeader, SAMFileWriter, SAMRecord,
    SAMRecordCoordinateComparator, SAMRecordError, SAMSortOrderChecker, SAMWriterError,
    SortOrder,
};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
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
    #[doc(hidden)]
    fn write_sorted_record(&mut self, mut record: SAMRecord) -> Result<()> {
        self.write_consumed(&mut record)
    }
    #[doc(hidden)]
    fn drain_records(&mut self, write: impl FnOnce(&mut Self) -> Result<()>) -> Result<()>
    where
        Self: Sized,
    {
        write(self)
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
    opaque_tags: bool,
    mate_spill: bool,
}
impl SortingCollectionCodec<SAMRecord> for SpillCodec {
    fn encode(&mut self, value: &SAMRecord, stream: &mut dyn Write) -> io::Result<()> {
        // An unchanged BAM payload follows the same checked encoder, but
        // the temporary run can accept the fixed fields as a single write.
        // Keep the general path for edited or synthesized records.
        if self.mate_spill
            || (self.defer_payload && value.getVariableBinaryRepresentation().is_some())
        {
            return BAMRecordCodec::encode_mate_spill(value, stream, &self.header);
        }
        BAMRecordCodec::encode_spill(value, stream, &self.header)
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<SAMRecord>> {
        BAMRecordCodec::decode_spill(stream, &self.header, self.defer_payload, self.opaque_tags)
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
    F: Fn(&SAMRecord, &SAMRecord) -> i32,
{
    /// For callers whose checked comparator is SAMRecordQueryNameComparator.
    /// Retain the original comparator for unusual keys and for merging runs.
    pub fn use_query_name_run_order(&mut self) {
        self.set_run_order(Sorter::mate_query_keys);
    }

    /// Opt in to the self-comparison made by a Java TreeSet on each
    /// insertion into an empty merge tree. For SAMRecordQueryNameComparator
    /// this can expose a malformed HI on an otherwise unique name.
    #[doc(hidden)]
    pub fn query_name_iterator(
        &mut self,
    ) -> std::result::Result<
        super::util::SortingCollectionIterator<'_, SAMRecord, C, F>,
        super::util::SortingError,
    > {
        self.iterator_with_singleton_check(true)
    }

    /// Only for private BAM runs decoded with decode_query_spill and
    /// this exact shared header. The same decoder is used synchronously
    /// for small runs and when parallel reading is unavailable.
    pub fn prepare_mate_spill_reader(&mut self, header: Arc<SAMFileHeader>) {
        self.prefetch_runs(
            move |stream| BAMRecordCodec::decode_query_spill(stream, &header),
            |row| {
                row.getVariableBinaryRepresentation()
                    .map_or(128 * 1024, <[u8]>::len)
            },
        );
    }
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
                opaque_tags: false,
                defer_payload: bam_output
                    && matches!(order, SortOrder::coordinate | SortOrder::queryname),
            },
            compare,
            limit,
            [directory],
        )?;
        if order == SortOrder::coordinate {
            records.set_run_order(Self::sort_keys);
        } else if order == SortOrder::queryname {
            if bam_output {
                records.set_run_order(Self::query_keys);
            } else {
                records.set_run_order(Self::text_query_keys);
            }
        }
        Ok(Self { records, failure })
    }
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

    fn sort_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        if rows.len() < 128 {
            return None;
        }
        let mut keys = Vec::with_capacity(rows.len());
        for (i, r) in rows.iter().enumerate() {
            let (pos, name) = Self::coordinate_key(r)?;
            keys.push((pos, name, i));
        }
        super::util::sort_projected_with_leaf(
            &mut keys,
            |a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.cmp(b.1))
                    .then_with(|| Self::coordinate_tie(&rows[a.2], &rows[b.2]))
            },
            |part, cmp| {
                // The low bit is the strand. A coordinate-sorted file may
                // still have arbitrary order within each position. Limit
                // this shortcut to a stable leaf so JDK partition boundaries
                // and the merge order of fully equal keys remain unchanged.
                if part.windows(2).all(|pair| pair[0].0 >> 1 <= pair[1].0 >> 1) {
                    for group in part.chunk_by_mut(|a, b| a.0 >> 1 == b.0 >> 1) {
                        if group.len() > 1 {
                            group.sort_by(cmp);
                        }
                    }
                } else {
                    part.sort_by(cmp);
                }
            },
        );
        Some(keys.into_iter().map(|(_, _, from)| from).collect())
    }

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
        super::util::sort_projected(&mut keys, |a, b| {
            a.0.cmp(&b.0).then_with(|| {
                let (l, r) = (&rows[a.1], &rows[b.1]);
                l.getReadName()
                    .cmp(&r.getReadName())
                    .then_with(|| Self::coordinate_tie(l, r))
            })
        });
        Some(keys.into_iter().map(|(_, from)| from).collect())
    }

    // Use the same flag precedence as SAMRecordQueryNameComparator. Unknown
    // pair designations do not define a total order and need its checked path.
    fn query_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        Self::query_order(rows, false, false)
    }
    fn text_query_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        Self::query_order(rows, false, true)
    }
    fn mate_query_keys(rows: &[SAMRecord]) -> Option<Vec<usize>> {
        Self::query_order(
            rows,
            rows.len() >= 8192 && u32::try_from(rows.len()).is_ok(),
            false,
        )
    }
    fn query_order(rows: &[SAMRecord], compact: bool, check_order: bool) -> Option<Vec<usize>> {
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
        // A SAM tag edit need not disturb the original queryname order.
        // Require strict increase, since any equal pair could consult HI
        // and the original comparator must handle that lookup and its errors.
        if check_order && keys.windows(2).all(|w| (w[0].0, w[0].1) < (w[1].0, w[1].1)) {
            return Some((0..rows.len()).collect());
        }
        // Only touch HI on a tie. If a checked getter fails, discard the
        // permutation and replay the original comparator on untouched rows.
        let failed = AtomicBool::new(false);
        let hi = |i: usize| {
            rows[i].projected_hit_index().unwrap_or_else(|| {
                failed.store(true, Ordering::Relaxed);
                None
            })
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
            super::util::sort_projected(&mut prefixes, |a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| compare(&keys[a.1 as usize], &keys[b.1 as usize]))
            });
            if failed.into_inner() {
                return None;
            }
            drop(keys);
            return Some(prefixes.into_iter().map(|(_, i)| i as usize).collect());
        }
        super::util::sort_projected(&mut keys, compare);
        if failed.into_inner() {
            return None;
        }
        Some(keys.into_iter().map(|(_, _, from)| from).collect())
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
        // The normal BAM sink can pass through unchanged bytes. Progress
        // observers and the separate mate prefetch decoder retain their
        // existing eager validation and error timing.
        let codec = self.records.spill_codec_mut();
        codec.opaque_tags = codec.defer_payload && !codec.mate_spill && progress.is_none();
        let check_singletons =
            codec.opaque_tags && codec.header.getSortOrder() == SortOrder::queryname;
        let iter = self.records.iterator_with_singleton_check(check_singletons);
        Self::check(&self.failure)?;
        for item in iter? {
            Self::check(&self.failure)?;
            let mut record = item?;
            if let Some(logger) = progress.as_mut() {
                sink.writeAlignment(&mut record)?;
                logger.record(&record);
            } else {
                sink.write_sorted_record(record)?;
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
            let codec = sorter.records.spill_codec_mut();
            codec.mate_spill = true;
            let header = codec.header.clone();
            sorter.records.prepare_mate_spill_reader(header);
            sorter.records.set_run_order(Sorter::mate_coordinate_keys);
        }
    }

    pub(super) fn presorted_coordinate(&self) -> bool {
        self.presorted && self.order == Some(SortOrder::coordinate)
    }
    pub(super) fn prepare_alignment(&mut self, alignment: &mut SAMRecord) -> Result<bool> {
        // Consecutive records or a pair often refer to the same sequence.
        // Cache only successful lookups in this writer's current dictionary.
        // install clears the cache, even when writing the new header fails.
        let cache = self.order == Some(SortOrder::coordinate)
            || (!self.bam_output && self.order == Some(SortOrder::queryname));
        if let (true, Some(header)) = (cache, self.header.as_ref()) {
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
    /// Write a record from a disposable batch without moving it to the
    /// output thread's allocator. Its file source is not updated. The batch
    /// owner clears the records after the writer returns.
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
            let result = if self.progress.is_none() {
                self.sink
                    .drain_records(|sink| sorter.drain(sink, &mut self.progress))
            } else {
                sorter.drain(&mut self.sink, &mut self.progress)
            };
            sorter.records.cleanup();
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
    fn close(&mut self) -> Result<()> {
        Self::close(self)
    }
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
