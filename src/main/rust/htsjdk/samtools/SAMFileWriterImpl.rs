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
    SAMRecordCoordinateComparator, SAMRecordError, SAMSortOrderChecker, SAMWriterError, SortOrder,
};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, OnceLock,
    },
};

type Result<T> = std::result::Result<T, SAMWriterError>;
static DEFAULT_MAX_RECORDS_IN_RAM: AtomicI32 = AtomicI32::new(500_000);

/// Hooks corresponding to the abstract writer operations in HTSJDK.
pub trait SAMWriterSink {
    fn writeAlignment(&mut self, alignment: &mut SAMRecord) -> Result<()>;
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
struct SpillCodec(Arc<SAMFileHeader>);
impl SortingCollectionCodec<SAMRecord> for SpillCodec {
    fn encode(&mut self, value: &SAMRecord, stream: &mut dyn Write) -> io::Result<()> {
        SortingCollectionCodec::encode(&mut BAMRecordCodec::new(self.0.clone()), value, stream)
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<SAMRecord>> {
        SortingCollectionCodec::decode(&mut BAMRecordCodec::new(self.0.clone()), stream)
    }
}

type Compare = Box<dyn Fn(&SAMRecord, &SAMRecord) -> i32 + Send + Sync>;
struct Sorter {
    records: SortingCollection<SAMRecord, SpillCodec, Compare>,
    failure: Arc<OnceLock<SAMRecordError>>,
}
impl Sorter {
    fn new(
        header: Arc<SAMFileHeader>,
        order: SortOrder,
        limit: i32,
        directory: &Path,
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
        let records = SortingCollection::newInstanceFromPaths(
            SpillCodec(header),
            compare,
            limit,
            [directory],
        )?;
        Ok(Self { records, failure })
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
            sink.writeAlignment(&mut record)?;
            if let Some(logger) = progress.as_mut() {
                logger.record(&record);
            }
        }
        Ok(())
    }
}

pub struct SAMFileWriterImpl<S = ()> {
    sink: S,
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
    pub fn withSink(sink: S) -> Self {
        Self {
            sink,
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
        self.header = Some(header.clone());
        self.order = Some(order);
        self.sink.writeHeaderRecord(&header)?;
        if self.presorted {
            if order == SortOrder::unsorted {
                self.presorted = false;
            }
            self.setSortOrderChecking(true)?;
        } else if order != SortOrder::unsorted {
            self.sorter = Some(Sorter::new(header, order, self.limit, &self.directory)?);
        }
        Ok(())
    }
    fn immediate(&mut self, alignment: &mut SAMRecord) -> Result<bool> {
        alignment.setHeaderStrict(self.header.clone())?;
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
        self.sink.writeAlignment(alignment)?;
        Ok(true)
    }
    fn enqueue(&mut self, record: SAMRecord) -> Result<()> {
        self.sorter.as_mut().ok_or_else(||SAMRecordError::NullPointer(
            "Cannot invoke \"htsjdk.samtools.util.SortingCollection.add(Object)\" because \"this.alignmentSorter\" is null".into()))?.add(record)
    }
    pub fn addAlignment(&mut self, mut alignment: SAMRecord) -> Result<()> {
        if self.immediate(&mut alignment)? {
            Ok(())
        } else {
            self.enqueue(alignment)
        }
    }
    /// Preserve header rebinding on the caller's record. A retained alignment
    /// is copied because the caller may reuse it after this call.
    pub fn addAlignmentMut(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        if self.immediate(alignment)? {
            Ok(())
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
            let result = sorter.drain(&mut self.sink, &mut self.progress);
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
