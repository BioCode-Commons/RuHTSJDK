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
    sync::{
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        mpsc, Arc, Mutex,
    },
    thread,
};

#[path = "Java17RunSort.rs"]
mod java17_run_sort;

// JDK 17 object sorting can split a group of equal keys across partitions.
// In particular the right half of an odd-length run can be larger. In that
// case a right pivot cuts the left side at its lower bound too. Preserve this
// order even when only the auxiliary tags distinguish the records.
fn merge_partition<T: Copy>(
    left: &[T],
    right: &[T],
    out: &mut [T],
    gran: usize,
    cmp: &impl Fn(&T, &T) -> std::cmp::Ordering,
) {
    if left.is_empty() {
        out.copy_from_slice(right);
        return;
    }
    if right.is_empty() {
        out.copy_from_slice(left);
        return;
    }
    if cmp(&left[left.len() - 1], &right[0]).is_lt() {
        out[..left.len()].copy_from_slice(left);
        out[left.len()..].copy_from_slice(right);
        return;
    }
    if left.len().max(right.len()) > gran {
        let (x, y) = if left.len() >= right.len() {
            let x = left.len() / 2;
            (x, right.partition_point(|v| cmp(v, &left[x]).is_lt()))
        } else {
            let y = right.len() / 2;
            (left.partition_point(|v| cmp(v, &right[y]).is_lt()), y)
        };
        let (lo, hi) = out.split_at_mut(x + y);
        merge_partition(&left[..x], &right[..y], lo, gran, cmp);
        merge_partition(&left[x..], &right[y..], hi, gran, cmp);
        return;
    }
    let (mut i, mut j) = (0, 0);
    while i < left.len() && j < right.len() {
        if cmp(&left[i], &right[j]).is_gt() {
            out[i + j] = right[j];
            j += 1
        } else {
            out[i + j] = left[i];
            i += 1
        }
    }
    if i == left.len() {
        out[i + j..].copy_from_slice(&right[j..])
    } else {
        out[i + j..].copy_from_slice(&left[i..])
    }
}

fn sort_parts<T: Copy + Send, F: Fn(&T, &T) -> std::cmp::Ordering + Sync>(
    items: &mut [T],
    scratch: &mut [T],
    gran: usize,
    cmp: &F,
    workers: usize,
    leaf: &(impl Fn(&mut [T], &F) + Sync),
) {
    let n = items.len();
    if n <= gran {
        leaf(items, cmp);
        return;
    }
    let half = n / 2;
    let quarter = half / 2;
    let (a, b) = items.split_at_mut(half);
    let (u, v) = scratch.split_at_mut(half);
    let (a0, a1) = a.split_at_mut(quarter);
    let (b0, b1) = b.split_at_mut(quarter);
    let (u0, u1) = u.split_at_mut(quarter);
    let (v0, v1) = v.split_at_mut(quarter);
    let sort = |data: &mut [T], buf: &mut [T]| {
        sort_parts(data, buf, gran, cmp, (workers / 4).max(1), leaf)
    };
    if workers >= 4 && n >= 16384 {
        std::thread::scope(|scope| {
            scope.spawn(|| sort(a0, u0));
            scope.spawn(|| sort(a1, u1));
            scope.spawn(|| sort(b0, v0));
            sort(b1, v1);
        });
    } else if workers >= 2 && n >= 16384 {
        std::thread::scope(|scope| {
            scope.spawn(|| {
                sort(a0, u0);
                sort(a1, u1)
            });
            sort(b0, v0);
            sort(b1, v1)
        });
    } else {
        sort(a0, u0);
        sort(a1, u1);
        sort(b0, v0);
        sort(b1, v1);
    }
    merge_partition(a0, a1, u, gran, cmp);
    merge_partition(b0, b1, v, gran, cmp);
    merge_partition(u, v, items, gran, cmp);
}

pub(crate) fn sort_projected<T: Copy + Send>(
    items: &mut [T],
    cmp: impl Fn(&T, &T) -> std::cmp::Ordering + Sync,
) {
    sort_projected_with_leaf(items, cmp, |part, compare| part.sort_by(compare));
}

// The leaf must compute exactly the stable order of the comparator.
// Reuse the same JDK partition tree even for already ordered runs.
pub(crate) fn sort_projected_with_leaf<T: Copy + Send, F: Fn(&T, &T) -> Ordering + Sync>(
    items: &mut [T],
    cmp: F,
    leaf: impl Fn(&mut [T], &F) + Sync,
) {
    const MIN: usize = 8192;
    let n = items.len();
    if n <= MIN {
        leaf(items, &cmp);
        return;
    }
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    if cpus <= 2 {
        leaf(items, &cmp);
        return;
    }
    let gran = MIN.max(n / (4 * (cpus - 1)));
    let mut scratch = items.to_vec();
    sort_parts(items, &mut scratch, gran, &cmp, cpus.min(32), &leaf);
}

const BUFFER_SIZE: i32 = 128 * 1024;

/// A separate clone is used per reader. Streams are borrowed for each call,
/// so a codec cannot retain a closed file. The hooks run once per new stream.
/// Return Ok(None) only at a clean record boundary.
pub trait SortingCollectionCodec<T>: Clone {
    /// Optional stable permutation for a private spill. Return None unless
    /// the codec knows the exact comparator and can preserve its diagnostics.
    /// In-memory sorting and explicit sort overrides keep their usual path.
    #[doc(hidden)]
    fn spillOrder(_rows: &[T]) -> Option<Vec<usize>> {
        None
    }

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

// A bounded hand-off for private mate-sort runs. Keep record validation
// and encoding on the caller and overlap only compression and file I/O.
const SPILL_CHUNK: usize = 128 * 1024;
struct SpillChunks(mpsc::SyncSender<Vec<u8>>);
impl Write for SpillChunks {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(SPILL_CHUNK);
        self.0
            .send(data[..n].to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        // The caller flushes the real stream after joining the worker.
        Ok(())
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
    pub(super) fn write<'a, T: 'a, C: SortingCollectionCodec<T>>(
        directories: &[PathBuf],
        records: impl IntoIterator<Item = &'a T>,
        codec: &mut C,
        format: SpillFormat,
    ) -> io::Result<Self> {
        Self::write_run(directories, records, codec, format, false)
    }

    fn write_run<'a, T: 'a, C: SortingCollectionCodec<T>>(
        directories: &[PathBuf],
        records: impl IntoIterator<Item = &'a T>,
        codec: &mut C,
        format: SpillFormat,
        pipeline: bool,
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
        let mut records = records.into_iter();
        if pipeline {
            thread::scope(|scope| -> io::Result<()> {
                let (send, receive) = mpsc::sync_channel::<Vec<u8>>(1);
                let output = &mut stream;
                let worker = thread::Builder::new()
                    .name("bam-sort-write".into())
                    .spawn_scoped(scope, move || -> io::Result<()> {
                        for block in receive {
                            output.write_all(&block)?;
                        }
                        Ok(())
                    });
                let Ok(worker) = worker else {
                    // No input has been consumed. Continue synchronously.
                    return Ok(());
                };
                let encoded = (|| -> io::Result<()> {
                    let mut chunks = BufWriter::with_capacity(SPILL_CHUNK, SpillChunks(send));
                    for record in records.by_ref() {
                        codec.encode(record, &mut chunks)?;
                    }
                    chunks.flush()
                })();
                // Keep the same BinaryCodec diagnostic and underlying
                // file error as a synchronous private BAM spill.
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                    .map_err(|error| {
                        io::Error::other(super::super::BAMRecordError::Io(
                            super::BinaryCodec::borrowed_write_error(error),
                        ))
                    })?;
                encoded
            })?;
        }
        for record in records {
            codec.encode(record, &mut stream)?;
        }
        stream.flush()?;
        drop(stream);
        Ok(path)
    }
}

// Optional read-ahead for private, independently decodable runs. Only
// complete records cross the channel. Errors take the place of the record
// that failed, so the ordinary heap still decides when they are observed.
type RunReader<T> =
    Box<dyn Fn(&mut Option<TempInputStream<File>>) -> Option<ReadAhead<T>> + Send + Sync>;
type Batch<T> = Vec<io::Result<T>>;

struct ReadAhead<T> {
    rows: std::vec::IntoIter<io::Result<T>>,
    receive: Option<Mutex<mpsc::Receiver<Batch<T>>>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl<T> ReadAhead<T> {
    fn start<D>(
        input: &mut Option<TempInputStream<File>>,
        decode: Arc<D>,
        bytes: fn(&T) -> usize,
    ) -> Option<Self>
    where
        T: Send + 'static,
        D: Fn(&mut dyn Read) -> io::Result<Option<T>> + Send + Sync + 'static,
    {
        // Keep the stream on the caller until the worker is ready.
        let (give, take) = mpsc::sync_channel::<TempInputStream<File>>(0);
        let (send, receive) = mpsc::sync_channel(0);
        let worker = thread::Builder::new()
            .name("bam-sort-read".into())
            .spawn(move || {
                let Ok(mut stream) = take.recv() else { return };
                loop {
                    let mut batch = Vec::with_capacity(128);
                    let mut used = 0usize;
                    while batch.len() < 128 && used < 128 * 1024 {
                        match decode(&mut stream) {
                            Ok(Some(row)) => {
                                used = used.saturating_add(bytes(&row));
                                batch.push(Ok(row));
                            }
                            end => {
                                if let Err(error) = end {
                                    batch.push(Err(error));
                                }
                                if !batch.is_empty() {
                                    let _ = send.send(batch);
                                }
                                return;
                            }
                        }
                    }
                    // Rendezvous bounds each run to one batch in use and one in preparation.
                    if send.send(batch).is_err() {
                        return;
                    }
                }
            })
            .ok()?;
        if let Err(error) = give.send(input.take()?) {
            *input = Some(error.0);
            let _ = worker.join();
            return None;
        }
        Some(Self {
            rows: Vec::new().into_iter(),
            receive: Some(Mutex::new(receive)),
            worker: Some(worker),
        })
    }
    fn read(&mut self) -> io::Result<Option<T>> {
        if let Some(row) = self.rows.next() {
            return row.map(Some);
        }
        let Some(receive) = &mut self.receive else {
            return Ok(None);
        };
        let Ok(batch) = receive.get_mut().unwrap_or_else(|e| e.into_inner()).recv() else {
            if let Some(worker) = self.worker.take() {
                worker
                    .join()
                    .unwrap_or_else(|p| std::panic::resume_unwind(p));
            }
            return Ok(None);
        };
        self.rows = batch.into_iter();
        self.rows.next().transpose()
    }
}
impl<T> Drop for ReadAhead<T> {
    fn drop(&mut self) {
        // Release a possibly blocked sender before joining on early close.
        drop(self.receive.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

enum RunSource<T, C> {
    Direct(TempInputStream<File>, C),
    Ahead(Box<ReadAhead<T>>),
}
impl<T, C: SortingCollectionCodec<T>> RunSource<T, C> {
    fn read(&mut self) -> io::Result<Option<T>> {
        match self {
            Self::Direct(stream, codec) => codec.decode(stream),
            Self::Ahead(reader) => reader.read(),
        }
    }
}
// SortingCollection uses PeekIterator over FileRecordIterator. Peeking the
// heap key consumes the current record and advances the codec once, even
// when the first record is the last one. A caller merging raw runs supplies
// its own peek, and SortingLongCollection has no such wrapper.
enum Lookahead<T> {
    Direct,
    Peeked(Option<T>),
}

struct Run<T, C> {
    id: usize,
    head: T,
    source: RunSource<T, C>,
    lookahead: Lookahead<T>,
}

impl<T, C: SortingCollectionCodec<T>> Run<T, C> {
    fn advance(&mut self) -> io::Result<Option<T>> {
        match &mut self.lookahead {
            Lookahead::Direct => self.source.read(),
            Lookahead::Peeked(None) => Ok(None),
            Lookahead::Peeked(current) => {
                let next = self.source.read()?;
                Ok(std::mem::replace(current, next))
            }
        }
    }
}

/// A min-heap avoids requiring Ord or materializing all records to merge.
pub(super) struct Merge<T, C> {
    heap: Vec<Run<T, C>>,
    check_singletons: bool,
}

impl<T, C: SortingCollectionCodec<T>> Merge<T, C> {
    pub(super) fn open(
        files: &[Spill],
        prototype: &C,
        compare: &impl Fn(&T, &T) -> i32,
    ) -> io::Result<Self> {
        Self::open_with(files, prototype, compare, None, false)
    }
    fn open_with(
        files: &[Spill],
        prototype: &C,
        compare: &impl Fn(&T, &T) -> i32,
        reader: Option<&RunReader<T>>,
        check_singletons: bool,
    ) -> io::Result<Self> {
        Self::open_with_count::<true>(
            files,
            prototype,
            compare,
            reader,
            check_singletons,
            files.len(),
        )
    }

    fn open_with_count<const PEEK: bool>(
        files: &[Spill],
        prototype: &C,
        compare: &impl Fn(&T, &T) -> i32,
        reader: Option<&RunReader<T>>,
        check_singletons: bool,
        run_count: usize,
    ) -> io::Result<Self> {
        let mut heap = Vec::with_capacity(files.len());
        // A small number of substantial runs can overlap independent
        // decompression with merging. A large fan-in stays synchronous.
        let reader = reader.filter(|_| {
            let cpus = thread::available_parallelism().map_or(1, usize::from);
            cpus >= 3 && files.len() <= cpus.saturating_sub(1).min(6)
        });
        // Bound aggregate buffering even with many spill files.
        let capacity = ((64 * 1024 * 1024 / run_count.max(1)).min(BUFFER_SIZE as usize)) as i32;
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
            let mut stream = Some(stream);
            let mut source = match reader.and_then(|open| open(&mut stream)) {
                Some(worker) => RunSource::Ahead(Box::new(worker)),
                None => {
                    RunSource::Direct(stream.expect("synchronous run retains its input"), codec)
                }
            };
            if let Some(head) = source.read()? {
                let lookahead = if PEEK && matches!(file.1, SpillFormat::Temporary) {
                    Lookahead::Peeked(source.read()?)
                } else {
                    Lookahead::Direct
                };
                // The first key inserted into an empty Java TreeMap is
                // compared to itself. For query order this can access HI.
                if check_singletons && heap.is_empty() {
                    compare(&head, &head);
                }
                heap.push(Run {
                    id,
                    head,
                    source,
                    lookahead,
                });
            }
        }
        let mut merge = Self {
            heap,
            check_singletons,
        };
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
        let check_next = self.check_singletons && self.heap.len() == 1;
        let first = self
            .heap
            .first_mut()
            .ok_or(SortingError::NoSuchElementException)?;
        let result = match first.advance() {
            Ok(Some(next)) => {
                // Polling the only run leaves the tree empty before reinsertion.
                if check_next {
                    compare(&next, &next);
                }
                Ok(std::mem::replace(&mut first.head, next))
            }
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

type RunOrder<T> = fn(&[T]) -> Option<Vec<usize>>;

/// Put each original source at its destination by following permutation cycles.
/// The source indices are consumed as the visited markers.
fn apply_order<T>(rows: &mut [T], mut sources: Vec<usize>) {
    debug_assert_eq!(rows.len(), sources.len());
    for start in 0..sources.len() {
        let mut pos = start;
        while sources[pos] != start {
            let next = std::mem::replace(&mut sources[pos], pos);
            rows.swap(pos, next);
            pos = next;
        }
        sources[pos] = pos;
    }
}

type SortKey<T> = fn(&T, &mut Vec<u8>) -> bool;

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
    java17_parallelism: usize,
    sort_key: Option<SortKey<T>>,
    custom_sort: Option<fn(&mut [T], &F)>,
    run_order: Option<RunOrder<T>>,
    checked_order: Option<RunOrder<T>>,
    run_reader: Option<RunReader<T>>,
    last_sample: Option<(usize, usize)>,
}

/// Opaque view over one temporary run created by this collection.
/// Keeping construction private prevents passing an arbitrary input file
/// directly to a writer that expects previously validated records.
#[doc(hidden)]
pub struct OrderedSpill<'a>(&'a mut dyn io::BufRead);
impl OrderedSpill<'_> {
    pub fn read_line(&mut self, into: &mut String) -> io::Result<usize> {
        self.0.read_line(into)
    }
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
            java17_parallelism: 0,
            sort_key: None,
            custom_sort: None,
            run_order: None,
            checked_order: None,
            run_reader: None,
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
        self.java17_parallelism = 1;
        self
    }

    /// Match the run partitioning and tie order of JDK 17 Arrays.parallelSort.
    /// Pass the common pool parallelism (usually available processors minus
    /// one). Values below two select the sequential order. Comparison callbacks
    /// stay on the invoking thread, allowing non-Sync records and comparators.
    /// The order of calls across independent partitions may differ from Java.
    #[must_use]
    pub fn withJava17RunSortForParallelism(mut self, parallelism: usize) -> Self {
        self.java17_parallelism = parallelism.max(1);
        self
    }

    /// Cache a complete bytewise key for each Java-compatible run. The
    /// appender must only append to the buffer. Comparing two keys must
    /// agree with the full comparator, including equality. Return false to
    /// decline caching for the whole run. Only the keys and their indices
    /// may be used on other threads. The records stay on the calling thread.
    /// Use only with pure comparators and immutable keys.
    #[must_use]
    pub fn withJava17SortKey(mut self, append: fn(&T, &mut Vec<u8>) -> bool) -> Self {
        self.sort_key = Some(append);
        self
    }

    /// Optionally filter a complete, unstarted in-memory collection before
    /// sorting. The predicate is planned against the entire input in insertion
    /// order. Do nothing if a run has spilled or the planner declines.
    pub fn retain_in_memory<P: FnMut(&T) -> bool>(&mut self, plan: impl FnOnce(&[T]) -> Option<P>) {
        if self.done && !self.started && !self.cleaned && self.files.is_empty() {
            if let Some(keep) = plan(self.records.make_contiguous()) {
                self.records.retain(keep);
            }
        }
    }

    /// Use compact indices for large runs with an infallible total order.
    /// Break comparator ties by input position to keep stable run ordering,
    /// including when the comparison returns equality for every element.
    pub fn parallel_stable_runs(&mut self)
    where
        T: Sync,
        F: Sync,
    {
        self.set_run_sort(|records, compare| {
            if records.len() < 32768
                || std::thread::available_parallelism().map_or(true, |n| n.get() < 3)
            {
                records.sort_by(|a, b| compare(a, b).cmp(&0));
                return;
            }
            let mut order: Vec<_> = (0..records.len()).collect();
            sort_projected(&mut order, |&a, &b| {
                compare(&records[a], &records[b]).cmp(&0).then(a.cmp(&b))
            });
            let mut destination = vec![0; records.len()];
            for (to, from) in order.into_iter().enumerate() {
                destination[from] = to;
            }
            for i in 0..destination.len() {
                while destination[i] != i {
                    let j = destination[i];
                    records.swap(i, j);
                    destination.swap(i, j);
                }
            }
        });
    }

    pub(crate) fn set_run_sort(&mut self, sort: fn(&mut [T], &F)) {
        self.custom_sort = Some(sort);
    }

    /// A successful projection must supply each source index exactly once
    /// in output order. None selects the original checked comparator.
    pub(crate) fn set_run_order(&mut self, order: RunOrder<T>) {
        self.run_order = Some(order);
    }

    /// Supply a stable permutation matching the comparator for eligible runs.
    /// Clearing the callback restores the existing run sorter during replay.
    /// Declined and invalid permutations use that sorter.
    #[doc(hidden)]
    pub fn set_checked_run_order(&mut self, order: Option<RunOrder<T>>) {
        self.checked_order = order;
    }

    fn is_permutation(order: &[usize], len: usize) -> bool {
        if order.len() != len {
            return false;
        }
        let mut seen = vec![false; len];
        order
            .iter()
            .all(|&i| i < len && !std::mem::replace(&mut seen[i], true))
    }

    pub(crate) fn spill_codec_mut(&mut self) -> &mut C {
        &mut self.codec
    }

    pub(crate) fn prefetch_runs(
        &mut self,
        decode: impl Fn(&mut dyn Read) -> io::Result<Option<T>> + Send + Sync + 'static,
        bytes: fn(&T) -> usize,
    ) where
        T: Send + 'static,
    {
        if self.limit >= 32_768 {
            let decode = Arc::new(decode);
            self.run_reader = Some(Box::new(move |input| {
                ReadAhead::start(input, decode.clone(), bytes)
            }));
        }
    }

    fn sort(&mut self) -> Result<(), SortingError> {
        if let Some(order) = self.sorted_sources()? {
            apply_order(self.records.make_contiguous(), order);
        }
        Ok(())
    }

    fn sorted_sources(&mut self) -> Result<Option<Vec<usize>>, SortingError> {
        let records = self.records.make_contiguous();
        let compare = &self.compare;
        if self.java17_parallelism != 0 {
            if let Some(key) = self.sort_key.filter(|_| records.len() >= 256) {
                return java17_run_sort::sort_cached(
                    records,
                    self.java17_parallelism,
                    compare,
                    key,
                )
                .map(|()| None);
            }
            return java17_run_sort::sort(records, self.java17_parallelism, compare).map(|()| None);
        }
        if let Some(order) = self.run_order.and_then(|project| project(records)) {
            return Ok(Some(order));
        }
        if let Some(order) = self
            .checked_order
            .and_then(|project| project(records))
            .filter(|order| Self::is_permutation(order, records.len()))
        {
            return Ok(Some(order));
        }
        if let Some(run_sort) = self.custom_sort {
            run_sort(records, compare);
        } else {
            records.sort_by(|a, b| compare(a, b).cmp(&0));
        }
        Ok(None)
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
        let projected = if self.java17_parallelism != 0
            || self.run_order.is_some()
            || self.checked_order.is_some()
            || self.custom_sort.is_some()
        {
            None
        } else {
            let rows = self.records.make_contiguous();
            C::spillOrder(rows).filter(|order| Self::is_permutation(order, rows.len()))
        };
        let order = match projected {
            Some(indices) => Some(indices),
            None => self.sorted_sources()?,
        };
        let rows = self.records.make_contiguous();
        // On success, the run is immediately discarded. Encode by source
        // index without physically permuting the records first.
        let result = check().and_then(|()| {
            let in_order = (0..rows.len()).map(|i| &rows[order.as_ref().map_or(i, |v| v[i])]);
            // Only the private SAM mate codec opts in to run prefetch.
            // Its stream-independent encoder preserves record order.
            let pipeline = self.run_reader.is_some()
                && rows.len() >= 32_768
                && thread::available_parallelism().is_ok_and(|n| n.get() >= 8);
            Spill::write_run(
                &self.directories,
                in_order,
                &mut self.codec,
                SpillFormat::Temporary,
                pipeline,
            )
            .map_err(|error| E::from(SortingError::from(error)))
        });
        // Preserve the previous sorted in-memory state on every error,
        // including failures opening, encoding or flushing the run.
        if result.is_err() {
            if let Some(order) = order {
                apply_order(rows, order);
            }
        }
        let file = result?;
        self.files.push(file);
        self.records.clear();
        Ok(())
    }

    /// Consume runs in creation order only when the encoder has proved
    /// that concatenation preserves comparator order. Rejecting the first
    /// run before reading any rows leaves the regular iterator available.
    #[doc(hidden)]
    pub fn try_replay_ordered_runs<S>(
        &mut self,
        begin: impl FnOnce(&mut C) -> Option<S>,
        mut visit: impl FnMut(&mut S, &mut C, &mut OrderedSpill<'_>) -> io::Result<bool>,
    ) -> io::Result<bool> {
        if !self.done
            || self.started
            || self.cleaned
            || !self.destructive
            || self.files.is_empty()
            || self.run_reader.is_some()
            || self
                .files
                .iter()
                .any(|file| !matches!(file.1, SpillFormat::Temporary))
        {
            return Ok(false);
        }
        let Some(mut state) = begin(&mut self.codec) else {
            return Ok(false);
        };
        let capacity = ((64 * 1024 * 1024 / self.files.len()).min(BUFFER_SIZE as usize)) as i32;
        // Open every input before writing the first row, as in Merge::open.
        let mut streams = Vec::with_capacity(self.files.len());
        for file in &self.files {
            let input = File::open(&file.0).map_err(|e| spill_error(&file.0, e))?;
            let mut stream = TempStreamFactory
                .tryWrapTempInputStream(input, capacity)
                .map_err(io::Error::other)?;
            let mut codec = self.codec.clone();
            codec.setInputStream(&mut stream)?;
            streams.push((codec, stream));
        }
        for (mut codec, stream) in streams {
            let mut input = BufReader::with_capacity(8192, stream);
            if !visit(&mut state, &mut codec, &mut OrderedSpill(&mut input))? {
                if self.started {
                    return Err(io::Error::other("A writer declined an active run replay"));
                }
                return Ok(false);
            }
            if !io::BufRead::fill_buf(&mut input)?.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unconsumed bytes in a sorted run",
                ));
            }
            self.started = true;
        }
        Ok(true)
    }

    /// Finish adding records and expose each sorted disk run separately.
    ///
    /// Use this when a caller's merge order or codec lookahead is observable.
    /// Runs open lazily in spill order and read synchronously, with the same
    /// aggregate buffer budget as a regular merge. Each iterator holds one
    /// decoded record ahead. An empty outer iterator means all records stayed
    /// in memory and should be read with the ordinary iterator.
    pub fn spill_run_iterators(
        &mut self,
    ) -> Result<
        impl ExactSizeIterator<Item = Result<SortingCollectionIterator<'_, T, C, F>, SortingError>> + '_,
        SortingError,
    >
    where
        T: Clone,
    {
        if self.cleaned {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot call iterator() after cleanup() was called.",
            )));
        }
        self.doneAdding()?;
        let n = self.files.len();
        if n != 0 {
            self.started = true;
        }
        let codec = &self.codec;
        let compare = &self.compare;
        Ok(self.files.iter().map(move |file| {
            let merge = Merge::open_with_count::<false>(
                std::slice::from_ref(file),
                codec,
                compare,
                None,
                false,
                n,
            )?;
            Ok(SortingCollectionIterator {
                source: Source::Disk(merge),
                compare,
            })
        }))
    }

    pub fn iterator(&mut self) -> Result<SortingCollectionIterator<'_, T, C, F>, SortingError>
    where
        T: Clone,
    {
        self.iterator_with_singleton_check(false)
    }

    pub(crate) fn iterator_with_singleton_check(
        &mut self,
        check_singletons: bool,
    ) -> Result<SortingCollectionIterator<'_, T, C, F>, SortingError>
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
            Source::Disk(Merge::open_with(
                &self.files,
                &self.codec,
                &self.compare,
                self.run_reader.as_ref(),
                check_singletons,
            )?)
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
            Some(Merge::open_with(
                &self.files,
                &self.codec,
                &self.compare,
                self.run_reader.as_ref(),
                false,
            )?)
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

#[cfg(test)]
mod singleton_tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Clone)]
    struct Byte;

    impl SortingCollectionCodec<u8> for Byte {
        fn encode(&mut self, value: &u8, stream: &mut dyn Write) -> io::Result<()> {
            stream.write_all(&[*value])
        }

        fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<u8>> {
            let mut byte = [0];
            Ok((stream.read(&mut byte)? != 0).then_some(byte[0]))
        }
    }

    #[test]
    fn singleton_checks_are_private_and_follow_empty_tree_insertions() {
        for check in [false, true] {
            let log = RefCell::new(Vec::new());
            let mut rows = SortingCollection::newInstance(
                Byte,
                |a: &u8, b: &u8| {
                    if std::ptr::eq(a, b) {
                        log.borrow_mut().push(*a);
                    }
                    i32::from(*a) - i32::from(*b)
                },
                2,
            )
            .unwrap();
            for n in [3, 4, 1, 2] {
                rows.add(n).unwrap();
            }
            let iter = if check {
                rows.iterator_with_singleton_check(true)
            } else {
                rows.iterator()
            }
            .unwrap();
            let order = iter.collect::<std::result::Result<Vec<_>, _>>().unwrap();
            rows.cleanup();
            assert_eq!(order, [1, 2, 3, 4]);
            if check {
                assert_eq!(*log.borrow(), [3, 4]);
            } else {
                assert!(log.borrow().is_empty());
            }
        }
    }
}
