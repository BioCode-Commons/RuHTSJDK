/*
 * The MIT License
 *
 * Copyright (c) 2018 The Broad Institute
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

//! Stable external sorting with independently decodable runs.
//!
//! The comparator returns a signed Java-style comparison. Each open run
//! owns a cloned codec and one head record. Ties across runs are broken by
//! creation order, so equal keys retain their original insertion order.
#![allow(non_snake_case)]

use super::{
    CloseableIterator, IteratorError, TempInputStream, TempOutputStream, TempStreamFactory,
};
use std::{
    cmp::Ordering,
    collections::VecDeque,
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering as AtomicOrdering},
};

#[path = "Java17RunSort.rs"]
mod java17_run_sort;

const BUFFER_SIZE: i32 = 128 * 1024;

/// A separate clone is used per reader. Streams are borrowed for each call,
/// so a codec cannot retain a closed file. The hooks run once per new stream.
/// Return Ok(None) only at a clean record boundary.
pub trait SortingCollectionCodec<T>: Clone {
    fn setOutputStream(&mut self, _stream: &mut dyn Write) -> io::Result<()> {
        Ok(())
    }
    fn setInputStream(&mut self, _stream: &mut dyn Read) -> io::Result<()> {
        Ok(())
    }
    fn encode(&mut self, value: &T, stream: &mut dyn Write) -> io::Result<()>;
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<T>>;
}

#[derive(Debug)]
pub enum SortingError {
    IllegalArgumentException(&'static str),
    IllegalStateException(Option<&'static str>),
    NoSuchElementException,
    RuntimeIOException(io::Error),
}

impl SortingError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgumentException(_) => "java.lang.IllegalArgumentException",
            Self::IllegalStateException(_) => "java.lang.IllegalStateException",
            Self::NoSuchElementException => "java.util.NoSuchElementException",
            Self::RuntimeIOException(_) => "htsjdk.samtools.util.RuntimeIOException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::IllegalArgumentException(message) => Some((*message).to_owned()),
            Self::IllegalStateException(message) => message.map(str::to_owned),
            Self::NoSuchElementException => None,
            Self::RuntimeIOException(error) => Some(error.to_string()),
        }
    }
}

impl From<io::Error> for SortingError {
    fn from(error: io::Error) -> Self {
        Self::RuntimeIOException(error)
    }
}
impl fmt::Display for SortingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            self.getMessage()
                .as_deref()
                .unwrap_or_else(|| self.className()),
        )
    }
}
impl std::error::Error for SortingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::RuntimeIOException(error) => Some(error),
            _ => None,
        }
    }
}

/// RAII also removes incomplete runs on codec failure or an early return.
pub(super) struct Spill(PathBuf, SpillFormat);

#[derive(Clone, Copy)]
pub(super) enum SpillFormat {
    Temporary,
    PlainLongs,
}

impl Drop for Spill {
    fn drop(&mut self) {
        if fs::remove_file(&self.0).map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |_| true) {
            super::nio::DeleteOnExitPathHook::forgetRemoved(&self.0);
        }
    }
}

fn spill_error(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        super::RuntimeIOException::withMessageAndCause(
            format!("{}: {error}", path.display()),
            error,
        ),
    )
}

// Attach the name at the file boundary. Both direct writes and buffered
// flushes can fail, and codec errors must retain their original types.
struct SpillOutput<'a> {
    path: &'a Path,
    file: File,
}

impl Write for SpillOutput<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.file.write(data).map_err(|e| spill_error(self.path, e))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush().map_err(|e| spill_error(self.path, e))
    }
}

impl Spill {
    fn create(directory: &Path, format: SpillFormat) -> io::Result<(Self, File)> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let pid = std::process::id();
        loop {
            let id = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
            let path = directory.join(format!("sortingcollection.{pid}.{id}.tmp"));
            match options.open(&path) {
                Ok(file) => {
                    let _ = super::nio::DeleteOnExitPathHook::add(&path);
                    return Ok((Self(path, format), file));
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(super::IOUtil::tempPathFailure(&path, error)),
            }
        }
    }

    /// Select by usable space before creating the run. A failure in the
    /// selected directory is observable, even if later paths are writable.
    pub(super) fn write<T, C: SortingCollectionCodec<T>>(
        directories: &[PathBuf],
        records: &[T],
        codec: &mut C,
        format: SpillFormat,
    ) -> io::Result<Self> {
        let (last, choices) = directories.split_last().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "At least one temp directory must be provided.",
            )
        })?;
        let mut chosen = last;
        for dir in choices {
            let free = super::io_util::available_space(dir)
                .map_err(|e| super::IOUtil::tempPathFailure(dir, e))?;
            if free > super::IOUtil::FIVE_GBS {
                chosen = dir;
                break;
            }
        }
        let (path, file) = Self::create(chosen, format)?;
        let file = SpillOutput {
            path: &path.0,
            file,
        };
        // SortingLongCollection uses plain DataOutputStream even with Snappy enabled.
        let mut stream = match format {
            SpillFormat::Temporary => TempStreamFactory
                .tryWrapTempOutputStream(file, BUFFER_SIZE)
                .map_err(io::Error::other)?,
            SpillFormat::PlainLongs => {
                TempOutputStream::Plain(BufWriter::with_capacity(BUFFER_SIZE as usize, file))
            }
        };
        codec.setOutputStream(&mut stream)?;
        for record in records {
            codec.encode(record, &mut stream)?;
        }
        stream.flush()?;
        drop(stream);
        Ok(path)
    }
}

struct Run<T, C> {
    id: usize,
    head: T,
    stream: TempInputStream<File>,
    codec: C,
}

/// A min-heap avoids requiring Ord or materializing all records to merge.
pub(super) struct Merge<T, C> {
    heap: Vec<Run<T, C>>,
}

impl<T, C: SortingCollectionCodec<T>> Merge<T, C> {
    pub(super) fn open(
        files: &[Spill],
        prototype: &C,
        compare: &impl Fn(&T, &T) -> i32,
    ) -> io::Result<Self> {
        let mut heap = Vec::with_capacity(files.len());
        // Bound aggregate buffering even with many spill files.
        let capacity = ((64 * 1024 * 1024 / files.len().max(1)).min(BUFFER_SIZE as usize)) as i32;
        for (id, file) in files.iter().enumerate() {
            let input = File::open(&file.0).map_err(|e| spill_error(&file.0, e))?;
            let mut stream = match file.1 {
                SpillFormat::Temporary => TempStreamFactory
                    .tryWrapTempInputStream(input, capacity)
                    .map_err(io::Error::other)?,
                SpillFormat::PlainLongs => {
                    TempInputStream::Plain(BufReader::with_capacity(capacity as usize, input))
                }
            };
            let mut codec = prototype.clone();
            codec.setInputStream(&mut stream)?;
            if let Some(head) = codec.decode(&mut stream)? {
                heap.push(Run {
                    id,
                    head,
                    stream,
                    codec,
                });
            }
        }
        let mut merge = Self { heap };
        for start in (0..merge.heap.len() / 2).rev() {
            merge.sift(start, compare);
        }
        Ok(merge)
    }

    fn less(&self, a: usize, b: usize, compare: &impl Fn(&T, &T) -> i32) -> bool {
        let (left, right) = (&self.heap[a], &self.heap[b]);
        match compare(&left.head, &right.head).cmp(&0) {
            Ordering::Equal => left.id < right.id,
            other => other.is_lt(),
        }
    }

    fn sift(&mut self, mut index: usize, compare: &impl Fn(&T, &T) -> i32) {
        while index < self.heap.len() / 2 {
            let mut child = index * 2 + 1;
            if child + 1 < self.heap.len() && self.less(child + 1, child, compare) {
                child += 1;
            }
            if !self.less(child, index, compare) {
                break;
            }
            self.heap.swap(child, index);
            index = child;
        }
    }
    pub(super) fn hasNext(&self) -> bool {
        !self.heap.is_empty()
    }
    pub(super) fn pop(&mut self, compare: &impl Fn(&T, &T) -> i32) -> Result<T, SortingError> {
        let first = self
            .heap
            .first_mut()
            .ok_or(SortingError::NoSuchElementException)?;
        let result = match first.codec.decode(&mut first.stream) {
            Ok(Some(next)) => Ok(std::mem::replace(&mut first.head, next)),
            Ok(None) => Ok(self.heap.swap_remove(0).head),
            Err(error) => {
                self.heap.swap_remove(0);
                Err(error.into())
            }
        };
        self.sift(0, compare);
        result
    }
}

/// Records are stored in RAM until the next add would exceed the threshold.
/// Each iterator borrows the collection exclusively. Drop it before creating
/// another iterator or cleaning up. Non-destructive in-memory reads clone T.
pub struct SortingCollection<T, C, F> {
    codec: C,
    compare: F,
    limit: usize,
    directories: Vec<PathBuf>,
    records: VecDeque<T>,
    files: Vec<Spill>,
    done: bool,
    started: bool,
    cleaned: bool,
    destructive: bool,
    consumed: bool,
    sample: bool,
    java17_run_sort: bool,
    last_sample: Option<(usize, usize)>,
}

impl<T, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> SortingCollection<T, C, F> {
    pub fn newInstance(
        codec: C,
        comparator: F,
        max_records_in_ram: i32,
    ) -> Result<Self, SortingError> {
        Self::newInstanceFromPaths(
            codec,
            comparator,
            max_records_in_ram,
            [std::env::temp_dir()],
        )
    }
    pub fn newInstanceWithSampling(
        codec: C,
        comparator: F,
        max_records_in_ram: i32,
        sample: bool,
    ) -> Result<Self, SortingError> {
        Self::newInstanceWithOptions(
            codec,
            comparator,
            max_records_in_ram,
            sample,
            [std::env::temp_dir()],
        )
    }
    pub fn newInstanceFromPaths<P: AsRef<Path>>(
        codec: C,
        comparator: F,
        max_records_in_ram: i32,
        directories: impl IntoIterator<Item = P>,
    ) -> Result<Self, SortingError> {
        Self::newInstanceWithOptions(codec, comparator, max_records_in_ram, false, directories)
    }
    pub fn newInstanceWithOptions<P: AsRef<Path>>(
        codec: C,
        comparator: F,
        max_records_in_ram: i32,
        sample: bool,
        directories: impl IntoIterator<Item = P>,
    ) -> Result<Self, SortingError> {
        if max_records_in_ram <= 0 {
            return Err(SortingError::IllegalArgumentException(
                "maxRecordsInRam must be > 0",
            ));
        }
        let directories: Vec<_> = directories
            .into_iter()
            .map(|d| d.as_ref().to_owned())
            .collect();
        if directories.is_empty() {
            return Err(SortingError::IllegalArgumentException(
                "At least one temp directory must be provided.",
            ));
        }
        Ok(Self {
            codec,
            compare: comparator,
            limit: max_records_in_ram as usize,
            directories,
            records: VecDeque::new(),
            files: Vec::new(),
            done: false,
            started: false,
            cleaned: false,
            destructive: true,
            consumed: false,
            sample,
            java17_run_sort: false,
            last_sample: None,
        })
    }

    /// Native sampling reports inline storage in bytes (total, per record)
    /// for the last automatic spill. This excludes allocations owned by T.
    pub fn recordSizeSample(&self) -> Option<(usize, usize)> {
        self.last_sample
    }

    pub fn add(&mut self, record: T) -> Result<(), SortingError> {
        self.addChecked(record, || Ok(()))
    }

    pub(crate) fn addChecked<E: From<SortingError>>(
        &mut self,
        record: T,
        check: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        if self.done {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot add after calling doneAdding()",
            ))
            .into());
        }
        if self.started {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot add after calling iterator()",
            ))
            .into());
        }
        if self.records.len() == self.limit {
            self.spillChecked(check)?;
            if self.sample {
                let size = std::mem::size_of::<T>();
                self.last_sample = Some((self.limit.saturating_mul(size), size));
            }
        }
        self.records.push_back(record);
        Ok(())
    }
    pub fn doneAdding(&mut self) -> Result<(), SortingError> {
        self.doneAddingChecked(|| Ok(()))
    }

    pub(crate) fn doneAddingChecked<E: From<SortingError>>(
        &mut self,
        check: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        if self.cleaned {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot call doneAdding() after cleanup() was called.",
            ))
            .into());
        }
        if self.done {
            return Ok(());
        }
        if !self.files.is_empty() {
            if !self.records.is_empty() {
                self.spillChecked(check)?;
            }
            self.records = VecDeque::new();
        }
        self.done = true;
        Ok(())
    }
    pub fn isDestructiveIteration(&self) -> bool {
        self.destructive
    }
    pub fn setDestructiveIteration(&mut self, destructive: bool) {
        self.destructive = destructive;
    }

    /// Use the sequential JDK 17 object sort for each in-memory run.
    ///
    /// Select this before adding records when compatibility requires the
    /// comparison sequence of a legacy comparator, such as Picard's wrapping
    /// coordinate subtraction. The native default requires a total order.
    /// A detected comparator contract violation returns IllegalArgumentException
    /// and leaves that run in its original order. Temporary storage is linear
    /// in the number of records and does not require cloning the records.
    ///
    /// JDK 17 uses this sequential path for up to 8192 records or a common
    /// pool parallelism of one. Larger parallel sorts and the merge of multiple
    /// spill files can give different orders for non-transitive comparisons.
    #[must_use]
    pub fn withJava17RunSort(mut self) -> Self {
        self.java17_run_sort = true;
        self
    }

    fn sort(&mut self) -> Result<(), SortingError> {
        let records = self.records.make_contiguous();
        let compare = &self.compare;
        if self.java17_run_sort {
            return java17_run_sort::sort(records, compare);
        }
        records.sort_by(|a, b| compare(a, b).cmp(&0));
        Ok(())
    }

    pub fn spillToDisk(&mut self) -> Result<(), SortingError> {
        self.spillChecked(|| Ok(()))
    }

    fn spillChecked<E: From<SortingError>>(
        &mut self,
        check: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), E> {
        if self.cleaned || self.consumed || (self.done && !self.files.is_empty()) {
            return Err(SortingError::IllegalStateException(Some(
                "Records no longer available for spilling.",
            ))
            .into());
        }
        self.sort()?;
        // Fallible SAM comparators record the first error while sorting.
        // Propagate it before creating the temporary file or encoding records.
        check()?;
        let file = Spill::write(
            &self.directories,
            self.records.make_contiguous(),
            &mut self.codec,
            SpillFormat::Temporary,
        )
        .map_err(SortingError::from)?;
        self.files.push(file);
        self.records.clear();
        Ok(())
    }

    pub fn iterator(&mut self) -> Result<SortingCollectionIterator<'_, T, C, F>, SortingError>
    where
        T: Clone,
    {
        if self.cleaned {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot call iterator() after cleanup() was called.",
            )));
        }
        self.doneAdding()?;
        self.started = true;
        let source = if self.files.is_empty() {
            if self.consumed {
                return Err(SortingError::IllegalStateException(Some(
                    "Cannot repeat destructive in-memory iteration.",
                )));
            }
            self.sort()?;
            if self.destructive {
                Source::Consume(&mut self.records, &mut self.consumed)
            } else {
                Source::Retain(self.records.iter())
            }
        } else {
            Source::Disk(Merge::open(&self.files, &self.codec, &self.compare)?)
        };
        Ok(SortingCollectionIterator {
            source,
            compare: &self.compare,
        })
    }
    /// Transfer the sorted stream into a caller that outlives its constructor.
    /// Retain the spill paths until the merge readers have been released.
    pub(crate) fn intoOwnedIterator(
        mut self,
    ) -> Result<impl CloseableIterator<Item = Result<T, SortingError>>, SortingError> {
        if self.cleaned {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot call iterator() after cleanup() was called.",
            )));
        }
        self.doneAdding()?;
        let merge = if self.files.is_empty() {
            if self.consumed {
                return Err(SortingError::IllegalStateException(Some(
                    "Cannot repeat destructive in-memory iteration.",
                )));
            }
            self.sort()?;
            None
        } else {
            Some(Merge::open(&self.files, &self.codec, &self.compare)?)
        };
        Ok(OwnedIterator { merge, owner: self })
    }

    pub fn cleanup(&mut self) {
        self.started = true;
        self.cleaned = true;
        self.records = VecDeque::new();
        self.files.clear();
    }
}

struct OwnedIterator<T, C, F> {
    merge: Option<Merge<T, C>>,
    owner: SortingCollection<T, C, F>,
}
impl<T, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> Iterator for OwnedIterator<T, C, F> {
    type Item = Result<T, SortingError>;
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.merge {
            Some(merge) => merge.hasNext().then(|| merge.pop(&self.owner.compare)),
            None => self.owner.records.pop_front().map(Ok),
        }
    }
}
impl<T, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> CloseableIterator
    for OwnedIterator<T, C, F>
{
    fn hasNext(&mut self) -> bool {
        match &self.merge {
            Some(merge) => merge.hasNext(),
            None => !self.owner.records.is_empty(),
        }
    }
    fn close(&mut self) {
        if let Some(merge) = &mut self.merge {
            merge.heap.clear();
        }
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(None))
    }
}

enum Source<'a, T, C> {
    Consume(&'a mut VecDeque<T>, &'a mut bool),
    Retain(std::collections::vec_deque::Iter<'a, T>),
    Disk(Merge<T, C>),
}

pub struct SortingCollectionIterator<'a, T, C, F> {
    source: Source<'a, T, C>,
    compare: &'a F,
}

impl<T: Clone, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32>
    SortingCollectionIterator<'_, T, C, F>
{
    pub fn hasNext(&self) -> bool {
        match &self.source {
            Source::Consume(queue, _) => !queue.is_empty(),
            Source::Retain(items) => items.len() != 0,
            Source::Disk(merge) => merge.hasNext(),
        }
    }
    pub fn nextOrError(&mut self) -> Result<T, SortingError> {
        match &mut self.source {
            Source::Consume(queue, consumed) => {
                let value = queue
                    .pop_front()
                    .ok_or(SortingError::NoSuchElementException)?;
                **consumed = true;
                Ok(value)
            }
            Source::Retain(items) => items
                .next()
                .cloned()
                .ok_or(SortingError::NoSuchElementException),
            Source::Disk(merge) => merge.pop(self.compare),
        }
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(None))
    }
    pub fn close(&mut self) {
        if let Source::Disk(merge) = &mut self.source {
            merge.heap.clear();
        }
    }
}
impl<T: Clone, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> Iterator
    for SortingCollectionIterator<'_, T, C, F>
{
    type Item = Result<T, SortingError>;
    fn next(&mut self) -> Option<Self::Item> {
        self.hasNext().then(|| self.nextOrError())
    }
}
impl<T: Clone, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> CloseableIterator
    for SortingCollectionIterator<'_, T, C, F>
{
    fn hasNext(&mut self) -> bool {
        Self::hasNext(self)
    }
    fn close(&mut self) {
        Self::close(self)
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Self::remove(self)
    }
}
