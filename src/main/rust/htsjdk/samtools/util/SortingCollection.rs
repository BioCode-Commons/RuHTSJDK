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

//! External sorting with independently decodable runs.
//!
//! The comparator returns a signed Java-style comparison. Each open run
//! owns a cloned codec and one head record. Ties across runs are broken by
//! creation order. Within a run, equal records have the order that HTSJDK gives
//! them on the same number of CPUs. Long runs differ there from the order of
//! insertion on three or more CPUs.
//!
//! The pool of [`super::parallelism`] compresses the runs and decompresses them ahead of the
//! merge. Only bytes go to the pool: the calling thread encodes, decodes and compares the
//! records. Claim: for every number of threads the runs, their files and the merged sequence
//! are the same, and an error comes from the same call.
//! - The limit alone decides when a run ends. `spillToDisk` returns when the file is complete
//!   or has failed.
//! - The file gets the same `write` calls, see [`super::SnappyOutputStream`].
//! - [`ReadAhead`] gives the bytes of the file in order, and an error behind the bytes before it.
//! - The order within a run depends on [`java_processors`], not on the number of threads.
#![allow(non_snake_case)]

use super::{
    parallelism::{java_processors, threads, Ordered},
    CloseableIterator, IteratorError, Log, TempFile, TempInputStream, TempOutputStream,
    TempStreamFactory,
};
use java_behavior::{
    object_sort::SortFailure,
    parallel_sort::parallel_sort_order,
    sorted_collections::{JavaComparator, JavaTreeSet},
};
use std::{
    cmp::Ordering,
    collections::VecDeque,
    convert::Infallible,
    fmt,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        Arc, OnceLock,
    },
};

/// `ForkJoinPool.commonPool().getParallelism()`: one less than the processors, but at least 1. The
/// documentation does not say so. It was observed on Java 17 with `-XX:ActiveProcessorCount` from 1
/// to 65536, where the largest value was 32767. Here it ends at 256, as the model of the sort was
/// compared with Java for a parallelism of 1 to 256. That can change the order of equal records only
/// for runs of more than 8,388,608 records on more than 257 processors: rule P2 in
/// docs/parallel_sort.md of java-behavior.
fn java_parallelism() -> u32 {
    (java_processors() - 1).clamp(1, 256) as u32
}

// Equivalence: EQH-EQUAL-RECORDS
/// Whether Picard can order equal records of a run in another way than they were added. Rule P1 in
/// docs/parallel_sort.md of java-behavior says when `Arrays.parallelSort` does the same as
/// `Arrays.sort`, whose documentation promises a stable sort: up to 8192 items, or with a
/// parallelism of 1. Both limits were found by experiment.
fn reorders_equal_records(length: usize) -> bool {
    length > 8192 && java_parallelism() > 1
}

/// A stable sort for an ordering that keeps the contract of a comparator. It uses up to
/// [`threads()`] threads.
///
/// Returns whether any two items are equal. If so, two neighbours in the result are. A sort
/// must have compared these with each other, as no other answers tell their order.
pub(crate) fn stable_sort<T: Copy + Send + Sync>(
    items: &mut [T],
    compare: impl Fn(&T, &T) -> Ordering + Sync,
) -> bool {
    fn halves<T: Copy + Send + Sync>(
        items: &mut [T],
        workers: usize,
        compare: &(impl Fn(&T, &T) -> Ordering + Sync),
    ) {
        if workers < 2 || items.len() < 16384 {
            items.sort_by(compare);
            return;
        }
        let middle = items.len() / 2;
        let (left, right) = items.split_at_mut(middle);
        std::thread::scope(|scope| {
            scope.spawn(|| halves(left, workers / 2, compare));
            halves(right, workers - workers / 2, compare);
        });
        if compare(&left[middle - 1], &right[0]).is_le() {
            return;
        }
        // The place to fill never passes the next element of the right half.
        let left = left.to_vec();
        let (mut a, mut b) = (0, middle);
        while a < left.len() {
            if b < items.len() && compare(&left[a], &items[b]).is_gt() {
                items[a + b - middle] = items[b];
                b += 1;
            } else {
                items[a + b - middle] = left[a];
                a += 1;
            }
        }
    }
    let equal = AtomicBool::new(false);
    halves(items, threads(), &|a: &T, b: &T| {
        let order = compare(a, b);
        if order.is_eq() {
            equal.store(true, AtomicOrdering::Relaxed);
        }
        order
    });
    equal.into_inner()
}

// Equivalence: EQH-EQUAL-RECORDS
/// The order in which `Arrays.parallelSort` leaves a run. `sorted` holds its records after a
/// stable sort, `ties` says whether any of them may be equal, and `index` tells where a record
/// was before. The two orders can only differ among equal records. If there are any, the model
/// sorts ranks, which compare like the records.
pub(crate) fn java_order<T>(
    sorted: &[T],
    ties: bool,
    index: impl Fn(&T) -> usize,
    equal: impl Fn(&T, &T) -> bool,
) -> Vec<usize> {
    if !ties || !reorders_equal_records(sorted.len()) {
        return sorted.iter().map(index).collect();
    }
    let mut ranks = vec![0u32; sorted.len()];
    let mut rank = 0;
    for pair in sorted.windows(2) {
        rank += u32::from(!equal(&pair[0], &pair[1]));
        ranks[index(&pair[1])] = rank;
    }
    if rank as usize + 1 == sorted.len() {
        return sorted.iter().map(index).collect();
    }
    let compare =
        |a, b| Ok::<_, Infallible>(i32::from(ranks[a] > ranks[b]) - i32::from(ranks[a] < ranks[b]));
    let (order, result) = parallel_sort_order(ranks.len(), java_parallelism(), threads(), compare);
    result.expect("ranks have a total order");
    order
}

// Equivalence: EQH-EQUAL-RECORDS
/// [`java_order`] for a comparator that cannot be shared between threads.
fn projected_order<T>(records: &[T], compare: &impl Fn(&T, &T) -> i32) -> Vec<usize> {
    let mut order: Vec<_> = (0..records.len()).collect();
    order.sort_by(|&a, &b| compare(&records[a], &records[b]).cmp(&0));
    java_order(
        &order,
        true,
        |&place| place,
        |&a, &b| compare(&records[a], &records[b]) == 0,
    )
}

// Equivalence: EQH-EQUAL-RECORDS
/// `Arrays.parallelSort` for an ordering that may break the contract of a comparator.
fn checked_order<T: Sync, F: Fn(&T, &T) -> i32 + Sync>(
    records: &[T],
    compare: &F,
) -> Result<Vec<usize>, SortingError> {
    let (order, result) =
        parallel_sort_order(records.len(), java_parallelism(), threads(), |a, b| {
            Ok::<_, Infallible>(compare(&records[a], &records[b]))
        });
    match result {
        Ok(()) => Ok(order),
        Err(SortFailure::IllegalArgument(message)) => {
            Err(SortingError::IllegalArgumentException(message))
        }
        Err(SortFailure::Comparison(never)) => match never {},
    }
}

const BUFFER_SIZE: i32 = 128 * 1024;

/// A separate clone is used per reader. Streams are borrowed for each call,
/// so a codec cannot retain a closed file. The hooks run once per new stream.
/// Return Ok(None) only at a clean record boundary.
pub trait SortingCollectionCodec<T>: Clone {
    /// Optional stable permutation for a private spill, equal records in the order in which they
    /// were added. Return None unless the codec knows the exact comparator and can preserve its
    /// diagnostics. The collection itself then orders equal records as HTSJDK does. In-memory
    /// sorting and collections with a sort of their own keep their usual path.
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
    /// Without Java's message, which names a variable of the comparator.
    NullPointerException,
    RuntimeIOException(io::Error),
}

impl SortingError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgumentException(_) => "java.lang.IllegalArgumentException",
            Self::IllegalStateException(_) => "java.lang.IllegalStateException",
            Self::NoSuchElementException => "java.util.NoSuchElementException",
            Self::NullPointerException => "java.lang.NullPointerException",
            Self::RuntimeIOException(_) => "htsjdk.samtools.util.RuntimeIOException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::IllegalArgumentException(message) => Some((*message).to_owned()),
            Self::IllegalStateException(message) => message.map(str::to_owned),
            Self::NoSuchElementException | Self::NullPointerException => None,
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

/// The file also goes on a codec failure or an early return.
pub(super) struct Spill(TempFile, SpillFormat);

#[derive(Clone, Copy)]
pub(super) enum SpillFormat {
    Temporary,
    PlainLongs,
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
        TempFile::create(directory, |pid, id| {
            format!("sortingcollection.{pid}.{id}.tmp")
        })
        .map(|(path, file)| (Self(path, format), file))
        .map_err(|(path, error)| super::IOUtil::tempPathFailure(&path, error))
    }

    pub(super) fn write<'a, T: 'a, C: SortingCollectionCodec<T>>(
        directories: &[PathBuf],
        records: impl IntoIterator<Item = &'a T>,
        codec: &mut C,
        format: SpillFormat,
        encoded: &mut usize,
    ) -> io::Result<Self> {
        Self::write_with(directories, codec, format, |codec, stream| {
            let mut records = records.into_iter().peekable();
            while let Some(record) = records.next() {
                if records.peek().is_none() {
                    stream.leave_pool();
                }
                after_writes(codec.encode(record, stream), stream)?;
                *encoded += 1;
            }
            Ok(())
        })
    }

    // Equivalence: EQH-SPILL-POOL
    /// Select by usable space before creating the run. A failure in the
    /// selected directory is observable, even if later paths are writable.
    fn write_with<T, C: SortingCollectionCodec<T>>(
        directories: &[PathBuf],
        codec: &mut C,
        format: SpillFormat,
        records: impl FnOnce(&mut C, &mut TempOutputStream<SpillOutput<'_>>) -> io::Result<()>,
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
            path: path.0.path(),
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
        stream.use_pool();
        codec.setOutputStream(&mut stream)?;
        records(codec, &mut stream)?;
        stream.flush()?;
        drop(stream);
        Ok(path)
    }
}

/// The failure of an earlier write comes before that of a record.
fn after_writes<W: Write>(
    encoded: io::Result<()>,
    stream: &mut TempOutputStream<W>,
) -> io::Result<()> {
    encoded.or_else(|error| stream.settle().and(Err(error)))
}

/// Appends what the codec's `encode` writes for a record and returns true, or returns its error.
/// A record can report the damage of a field only once, so nobody may ask it again. Returns
/// false, without any other effect, if only the calling thread can encode the record: if this
/// depends on earlier records, or does more than write.
type EncodeAhead<T> = Arc<dyn Fn(&T, &mut Vec<u8>) -> io::Result<bool> + Send + Sync>;

/// A sorted run that several threads read.
struct SharedRun<T> {
    records: Vec<T>,
    order: Option<Vec<usize>>,
}
impl<T> SharedRun<T> {
    fn get(&self, index: usize) -> &T {
        &self.records[self.order.as_ref().map_or(index, |order| order[index])]
    }
}

/// The records of a run from `start` to `done`. The calling thread encodes those from there to
/// `end`, unless the record at `done` has failed.
struct Encoded {
    bytes: Vec<u8>,
    start: usize,
    done: usize,
    end: usize,
    result: io::Result<()>,
}

/// Bytes that one job should encode, about a quarter of a millisecond.
const ENCODED: usize = 128 * 1024;

// Equivalence: EQH-SPILL-POOL
/// Write a run whose records the pool encodes. The stream gets the bytes of `Spill::write` in
/// the same order, and the first failure is the same.
fn write_in_pool<T, C>(
    directories: &[PathBuf],
    run: &Arc<SharedRun<T>>,
    codec: &mut C,
    encode: &EncodeAhead<T>,
    encoded: &mut usize,
) -> io::Result<Spill>
where
    T: Send + Sync + 'static,
    C: SortingCollectionCodec<T>,
{
    Spill::write_with(
        directories,
        codec,
        SpillFormat::Temporary,
        |codec, stream| {
            let last = run.records.len() - 1;
            let mut jobs = Ordered::new();
            let mut spare: Vec<Vec<u8>> = Vec::new();
            let (mut next, mut count) = (0, 64);
            let result = loop {
                while next < last && !jobs.is_full() {
                    let (run, encode) = (run.clone(), encode.clone());
                    let (start, end) = (next, last.min(next + count));
                    let mut bytes = spare.pop().unwrap_or_default();
                    jobs.submit(move || {
                        bytes.clear();
                        let (mut done, mut result) = (start, Ok(()));
                        while done < end && bytes.len() < 8 * ENCODED {
                            let length = bytes.len();
                            match encode(run.get(done), &mut bytes) {
                                Ok(true) => done += 1,
                                other => {
                                    bytes.truncate(length);
                                    result = other.map(|_| ());
                                    break;
                                }
                            }
                        }
                        Encoded {
                            bytes,
                            start,
                            done,
                            end,
                            result,
                        }
                    });
                    next = end;
                }
                let Some(chunk) = jobs.take() else {
                    break Ok(());
                };
                // Short records in large numbers, long ones alone.
                let records = (chunk.done - chunk.start).max(1);
                *encoded = chunk.done;
                count = (records * ENCODED / chunk.bytes.len().max(1)).clamp(1, 1024);
                let mut result = chunk.result;
                if let Err(error) = stream.write_all(&chunk.bytes) {
                    // The codec adds its text when it meets the failure again, here with the last
                    // record, which nobody has asked yet. The file has a gap even if it does not.
                    let failure = io::Error::new(error.kind(), error.to_string());
                    stream.fail_next(error);
                    result = codec.encode(run.get(last), stream).and(Err(failure));
                } else {
                    for index in chunk.done..chunk.end {
                        if result.is_ok() {
                            result = codec.encode(run.get(index), stream);
                            *encoded += usize::from(result.is_ok());
                        }
                    }
                }
                if result.is_err() {
                    break after_writes(result, stream);
                }
                spare.push(chunk.bytes);
            };
            // The run belongs to this thread again when all jobs have ended.
            while jobs.take().is_some() {}
            result?;
            stream.leave_pool();
            after_writes(codec.encode(run.get(last), stream), stream)
        },
    )
}

type WriteRun<T, C> =
    fn(&[PathBuf], &Arc<SharedRun<T>>, &mut C, &EncodeAhead<T>, &mut usize) -> io::Result<Spill>;

/// How a collection lets the pool work on its records, see `encode_in_pool`.
struct InPool<T, C> {
    encode: EncodeAhead<T>,
    write: WriteRun<T, C>,
}

/// The largest part of a spill file that the pool prepares at once.
const READ_AHEAD: usize = 128 * 1024;

// Equivalence: EQH-SPILL-POOL
/// Part of a spill file, and the stream behind it.
struct Chunk {
    stream: TempInputStream<File>,
    bytes: Vec<u8>,
    length: usize,
    result: io::Result<()>,
}
impl Chunk {
    fn fill(mut self) -> Self {
        self.length = 0;
        while self.result.is_ok() && self.length < self.bytes.len() {
            let space = &mut self.bytes[self.length..];
            let n = match self.stream.fill_buf() {
                Ok([]) => break,
                Ok(data) => {
                    let n = data.len().min(space.len());
                    space[..n].copy_from_slice(&data[..n]);
                    n
                }
                Err(error) => {
                    self.result = Err(error);
                    break;
                }
            };
            self.stream.consume(n);
            self.length += n;
        }
        self
    }
}

// Equivalence: EQH-SPILL-POOL
/// Reads a spill file with one chunk in use and the next one in preparation.
struct ReadAhead {
    next: Ordered<Chunk>,
    bytes: Vec<u8>,
    length: usize,
    position: usize,
    error: Option<io::Error>,
}
impl ReadAhead {
    fn new(stream: TempInputStream<File>, size: usize) -> Self {
        let mut next = Ordered::new();
        let chunk = Chunk {
            stream,
            bytes: vec![0; size],
            length: 0,
            result: Ok(()),
        };
        next.submit(|| chunk.fill());
        Self {
            next,
            bytes: vec![0; size],
            length: 0,
            position: 0,
            error: None,
        }
    }
    /// Take the next chunk. Return false at the end of the file.
    fn advance(&mut self) -> io::Result<bool> {
        if let Some(error) = self.error.take() {
            return Err(error);
        }
        let Some(mut chunk) = self.next.take() else {
            return Ok(false);
        };
        std::mem::swap(&mut self.bytes, &mut chunk.bytes);
        self.length = chunk.length;
        self.position = 0;
        match std::mem::replace(&mut chunk.result, Ok(())) {
            Err(error) => self.error = Some(error),
            Ok(()) if self.length == self.bytes.len() => self.next.submit(|| chunk.fill()),
            Ok(()) => {}
        }
        Ok(true)
    }
}
impl Read for ReadAhead {
    fn read(&mut self, mut data: &mut [u8]) -> io::Result<usize> {
        let mut count = 0;
        while !data.is_empty() {
            let rest = &self.bytes[self.position..self.length];
            if rest.is_empty() {
                if !self.advance()? {
                    break;
                }
                continue;
            }
            let n = data.len().min(rest.len());
            data[..n].copy_from_slice(&rest[..n]);
            self.position += n;
            data = &mut data[n..];
            count += n;
        }
        Ok(count)
    }
}

enum RunInput {
    Direct(TempInputStream<File>),
    Ahead(ReadAhead),
}
impl Read for RunInput {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Direct(stream) => stream.read(data),
            Self::Ahead(stream) => stream.read(data),
        }
    }
}
struct Run<T, C> {
    id: usize,
    head: T,
    /// HTSJDK has decoded this one as well: its file iterator is one record
    /// ahead, and so is the PeekIterator around it as soon as it is compared.
    /// A bad record in a spill file therefore shows up two records early.
    next: Option<T>,
    input: RunInput,
    codec: C,
}

// Equivalence: EQH-SORTED-RUNS
/// A min-heap avoids requiring Ord or materializing all records to merge.
pub(super) struct Merge<T, C> {
    heap: Vec<Run<T, C>>,
}

impl<T, C: SortingCollectionCodec<T>> Run<T, C> {
    // Equivalence: EQH-SPILL-POOL
    /// The runs that are not empty, each with its first record.
    fn open(files: &[Spill], prototype: &C) -> io::Result<Vec<Self>> {
        let mut runs = Vec::with_capacity(files.len());
        // Bound aggregate buffering even with many spill files.
        let capacity = ((64 * 1024 * 1024 / files.len().max(1)).min(BUFFER_SIZE as usize)) as i32;
        for (id, file) in files.iter().enumerate() {
            let path = file.0.path();
            let input = File::open(path).map_err(|e| spill_error(path, e))?;
            // The two chunks of all runs together take at most 64 MiB.
            let chunk = (32 * 1024 * 1024 / files.len()).min(READ_AHEAD);
            let long = input.metadata().is_ok_and(|m| m.len() > chunk as u64);
            let stream = match file.1 {
                SpillFormat::Temporary => TempStreamFactory
                    .tryWrapTempInputStream(input, capacity)
                    .map_err(io::Error::other)?,
                SpillFormat::PlainLongs => {
                    TempInputStream::Plain(BufReader::with_capacity(capacity as usize, input))
                }
            };
            let ahead = threads() > 1 && long && chunk >= READ_AHEAD / 4;
            let mut input = if ahead && matches!(stream, TempInputStream::Snappy(_)) {
                RunInput::Ahead(ReadAhead::new(stream, chunk))
            } else {
                RunInput::Direct(stream)
            };
            let mut codec = prototype.clone();
            codec.setInputStream(&mut input)?;
            if let Some(head) = codec.decode(&mut input)? {
                let next = codec.decode(&mut input)?;
                runs.push(Run {
                    id,
                    head,
                    next,
                    input,
                    codec,
                });
            }
        }
        Ok(runs)
    }
    /// Returns `head` and moves on. None: `head` is the last record.
    fn advance(&mut self) -> io::Result<Option<T>> {
        let Some(next) = self.next.take() else {
            return Ok(None);
        };
        self.next = self.codec.decode(&mut self.input)?;
        Ok(Some(std::mem::replace(&mut self.head, next)))
    }
}

impl<T, C: SortingCollectionCodec<T>> Merge<T, C> {
    pub(super) fn open(
        files: &[Spill],
        prototype: &C,
        compare: &impl Fn(&T, &T) -> i32,
    ) -> io::Result<Self> {
        let mut merge = Self {
            heap: Run::open(files, prototype)?,
        };
        merge.enter_empty(compare);
        for start in (0..merge.heap.len() / 2).rev() {
            merge.sift(start, compare);
        }
        Ok(merge)
    }

    // Equivalence: EQH-SORTED-RUNS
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
        let result = match first.advance() {
            Ok(Some(head)) => {
                if self.heap.len() == 1 {
                    self.enter_empty(compare);
                }
                Ok(head)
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

    // Equivalence: EQH-SORTED-RUNS
    /// A `TreeSet` compares the element that enters it while it is empty with itself. The
    /// comparator can fail even then, for example at a tag of the wrong type.
    fn enter_empty(&self, compare: &impl Fn(&T, &T) -> i32) {
        if let Some(run) = self.heap.first() {
            let _ = compare(&run.head, &run.head);
        }
    }
}

// Equivalence: EQH-SORTED-RUNS
/// `PeekFileRecordIteratorComparator`
struct ByHead<F>(F);
impl<T, C, F: Fn(&T, &T) -> i32> JavaComparator<Box<Run<T, C>>> for ByHead<F> {
    type Error = Infallible;
    fn compare(&mut self, a: &Box<Run<T, C>>, b: &Box<Run<T, C>>) -> Result<i32, Infallible> {
        Ok(match (self.0)(&a.head, &b.head) {
            0 => a.id as i32 - b.id as i32,
            other => other,
        })
    }
}

// Equivalence: EQH-SORTED-RUNS
/// What is left of the spill files.
enum Merged<T, C, F: Fn(&T, &T) -> i32> {
    /// The comparator is a total preorder of the records.
    Heap(Merge<T, C>, F),
    /// The comparator may contradict itself. The sequence then depends on the comparisons that
    /// are made, so the runs are in a `TreeSet`, as in `MergingIterator`.
    Tree(JavaTreeSet<Box<Run<T, C>>, ByHead<F>>),
}

impl<T, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> Merged<T, C, F> {
    fn open(files: &[Spill], prototype: &C, compare: F, checked: bool) -> io::Result<Self> {
        Log::getInstance("SortingCollection")
            .debugLazy(|| format!("Creating merging iterator from {} files", files.len()));
        if !checked {
            return Ok(Self::Heap(
                Merge::open(files, prototype, &compare)?,
                compare,
            ));
        }
        let mut queue = JavaTreeSet::new(ByHead(compare));
        for run in Run::open(files, prototype)? {
            let Ok(_) = queue.add(Box::new(run));
        }
        Ok(Self::Tree(queue))
    }
    fn hasNext(&self) -> bool {
        match self {
            Self::Heap(merge, _) => merge.hasNext(),
            Self::Tree(queue) => !queue.is_empty(),
        }
    }
    fn pop(&mut self) -> Result<T, SortingError> {
        let queue = match self {
            Self::Heap(merge, compare) => return merge.pop(compare),
            Self::Tree(queue) => queue,
        };
        let mut run = queue
            .poll_first()
            .ok_or(SortingError::NoSuchElementException)?;
        Ok(match run.advance()? {
            Some(head) => {
                let Ok(_) = queue.add(run);
                head
            }
            None => run.head,
        })
    }
    fn close(&mut self) {
        match self {
            Self::Heap(merge, _) => merge.heap.clear(),
            Self::Tree(queue) => queue.clear(),
        }
    }
}

type RunOrder<T> = Box<dyn Fn(&[T]) -> Option<Vec<usize>> + Send + Sync>;
type CheckedOrder<T, F> = fn(&[T], &F) -> Result<Vec<usize>, SortingError>;
type KeyOrder<T> = Box<dyn Fn(&[T]) -> Result<Vec<usize>, SortingError> + Send + Sync>;
/// The comparator of [`SortingCollection::newFallible`].
pub type FallibleComparator<T> = Box<dyn Fn(&T, &T) -> i32 + Send + Sync>;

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

// Equivalence: EQH-SORTED-RUNS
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
    /// A spill failed after it had encoded some records. HTSJDK has given those up.
    released: bool,
    sample: bool,
    checked_order: Option<CheckedOrder<T, F>>,
    /// The same by keys, instead of `checked_order`.
    key_order: Option<KeyOrder<T>>,
    /// Whether a comparison has failed, see [`Self::newFallible`].
    failed: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    /// If set, a run needs `checked_order` only if this is true for one of its records.
    suspect: Option<fn(&T) -> bool>,
    /// Whether `checked_order` has sorted a run.
    checked: bool,
    custom_sort: Option<fn(&mut [T], &F)>,
    run_order: Option<RunOrder<T>>,
    in_pool: Option<InPool<T, C>>,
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

impl<T: Sync + 'static, C: SortingCollectionCodec<T>>
    SortingCollection<T, C, FallibleComparator<T>>
{
    // Equivalence: EQH-EQUAL-RECORDS
    /// A collection for a comparator that can fail or break its contract. It sorts as
    /// [`Self::withJava17RunSort`] says. A failure goes to `failure`, where the caller has to look
    /// for it after each call. If several parts of a run fail, it is that of the first part and
    /// not that of the fastest thread. A run whose sort has failed is not written.
    pub fn newFallible<E: Send + Sync + 'static, P: AsRef<Path>>(
        codec: C,
        compare: impl Fn(&T, &T) -> Result<i32, E> + Send + Sync + 'static,
        failure: Arc<OnceLock<E>>,
        max_records_in_ram: i32,
        directories: impl IntoIterator<Item = P>,
    ) -> Result<Self, SortingError> {
        let compare = Arc::new(compare);
        let (run_compare, run_failure) = (compare.clone(), failure.clone());
        let seen = failure.clone();
        let comparator: FallibleComparator<T> = Box::new(move |a, b| {
            if failure.get().is_some() {
                return 0;
            }
            compare(a, b).unwrap_or_else(|error| {
                let _ = failure.set(error);
                0
            })
        });
        let mut rows =
            Self::newInstanceFromPaths(codec, comparator, max_records_in_ram, directories)?;
        rows.failed = Some(Box::new(move || seen.get().is_some()));
        rows.key_order = Some(Box::new(move |records| {
            let (order, result) =
                parallel_sort_order(records.len(), java_parallelism(), threads(), |a, b| {
                    run_compare(&records[a], &records[b])
                });
            match result {
                Ok(()) => Ok(order),
                Err(SortFailure::IllegalArgument(message)) => {
                    Err(SortingError::IllegalArgumentException(message))
                }
                Err(SortFailure::Comparison(error)) => {
                    let _ = run_failure.set(error);
                    Ok((0..records.len()).collect())
                }
            }
        }));
        Ok(rows)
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
            released: false,
            sample,
            checked_order: None,
            key_order: None,
            failed: None,
            suspect: None,
            checked: false,
            custom_sort: None,
            run_order: None,
            in_pool: None,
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

    /// Sort and merge the runs with the models of `Arrays.parallelSort` and `TreeSet`.
    ///
    /// Select this before adding records if the comparator may break its contract, such as
    /// Picard's wrapping subtraction of coordinates. The default requires a total order. A
    /// violation that Java notices returns IllegalArgumentException and leaves the run in its
    /// original order. The records are not cloned.
    #[must_use]
    pub fn withJava17RunSort(mut self) -> Self
    where
        T: Sync,
        F: Sync,
    {
        self.use_checked_order();
        self
    }

    // Equivalence: EQH-EQUAL-RECORDS
    /// As [`Self::withJava17RunSort`], but only for runs with a record for which `suspect` is
    /// true, and for the merge after such a run. The comparator must keep its contract for all
    /// other records together. An example is a difference of coordinates that overflows only
    /// if one of them is negative.
    #[must_use]
    pub fn withJava17RunSortIf(mut self, suspect: fn(&T) -> bool) -> Self
    where
        T: Sync,
        F: Sync,
    {
        self.use_checked_order();
        self.suspect = Some(suspect);
        self
    }

    // Equivalence: EQH-EQUAL-RECORDS
    /// As [`Self::withJava17RunSortIf`], for records that threads cannot share. `compare` must
    /// give the answers of the comparator from the keys.
    #[must_use]
    pub fn withJava17KeySortIf<K: Sync>(
        mut self,
        suspect: fn(&T) -> bool,
        key: impl Fn(&T) -> K + Send + Sync + 'static,
        compare: impl Fn(&K, &K) -> i32 + Send + Sync + 'static,
    ) -> Self {
        self.key_order = Some(Box::new(move |records| {
            checked_order(&records.iter().map(&key).collect::<Vec<_>>(), &compare)
        }));
        self.suspect = Some(suspect);
        self
    }

    pub(crate) fn use_checked_order(&mut self)
    where
        T: Sync,
        F: Sync,
    {
        self.checked_order = Some(checked_order);
    }

    // Equivalence: EQH-SORTED-RUNS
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

    // Equivalence: EQH-SORTED-RUNS
    /// Use compact indices for large runs with an infallible total order.
    /// The order of equal records is that in which they were added.
    pub fn parallel_stable_runs(&mut self)
    where
        T: Sync,
        F: Sync,
    {
        self.set_run_sort(|records, compare| {
            if records.len() < 32768 || threads() < 3 {
                records.sort_by(|a, b| compare(a, b).cmp(&0));
                return;
            }
            let mut order: Vec<_> = (0..records.len()).collect();
            stable_sort(&mut order, |&a, &b| {
                compare(&records[a], &records[b]).cmp(&0)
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
    /// in output order. None selects the comparator of the collection. The comparator must be
    /// a total preorder of all records of all runs for which the projection succeeds.
    pub(crate) fn set_run_order(
        &mut self,
        order: impl Fn(&[T]) -> Option<Vec<usize>> + Send + Sync + 'static,
    ) {
        self.run_order = Some(Box::new(order));
    }

    // Equivalence: EQH-EQUAL-RECORDS
    /// Sort each run by keys, which compare like the records. The comparator sorts a run if
    /// `key` has none for one of its records.
    pub fn sort_runs_by_key<K: Ord + Copy + Send + Sync>(
        &mut self,
        key: impl Fn(&T) -> Option<K> + Send + Sync + 'static,
    ) {
        self.set_run_order(move |records| {
            let mut keys = Vec::with_capacity(records.len());
            for (index, record) in records.iter().enumerate() {
                keys.push((key(record)?, index));
            }
            let ties = stable_sort(&mut keys, |a, b| a.0.cmp(&b.0));
            Some(java_order(&keys, ties, |key| key.1, |a, b| a.0 == b.0))
        });
    }

    // Equivalence: EQH-SPILL-POOL
    /// Let the pool encode the records of long runs.
    /// `encode` appends what the codec writes for a record and returns true, or returns its
    /// error. It returns false, and has no other effect, if the codec depends on earlier
    /// records or does more than write. The calling thread then uses the codec.
    #[doc(hidden)]
    pub fn encode_in_pool(
        &mut self,
        encode: impl Fn(&T, &mut Vec<u8>) -> io::Result<bool> + Send + Sync + 'static,
    ) where
        T: Send + Sync + 'static,
    {
        if threads() > 1 {
            self.in_pool = Some(InPool {
                encode: Arc::new(encode),
                write: write_in_pool,
            });
        }
    }

    pub(crate) fn spill_codec_mut(&mut self) -> &mut C {
        &mut self.codec
    }

    fn sort(&mut self) -> Result<(), SortingError> {
        if let Some(order) = self.sorted_sources()? {
            apply_order(self.records.make_contiguous(), order);
        }
        Ok(())
    }

    // Equivalence: EQH-EQUAL-RECORDS
    fn sorted_sources(&mut self) -> Result<Option<Vec<usize>>, SortingError> {
        // HTSJDK replaces each encoded record by null. Its comparator fails at the next
        // sort, so that a writer that is closed after the failure writes none of them.
        if self.released {
            return Err(SortingError::NullPointerException);
        }
        let records = self.records.make_contiguous();
        let compare = &self.compare;
        if let Some(order) = self.run_order.as_ref().and_then(|project| project(records)) {
            return Ok(Some(order));
        }
        if self
            .suspect
            .is_none_or(|suspect| records.iter().any(suspect))
        {
            let order = match (&self.key_order, self.checked_order) {
                (Some(sort), _) => Some(sort(records)),
                (None, sort) => sort.map(|sort| sort(records, compare)),
            };
            if let Some(order) = order {
                self.checked = true;
                return order.map(Some);
            }
        }
        if let Some(run_sort) = self.custom_sort {
            run_sort(records, compare);
        } else if reorders_equal_records(records.len()) {
            return Ok(Some(projected_order(records, compare)));
        } else {
            records.sort_by(|a, b| compare(a, b).cmp(&0));
        }
        Ok(None)
    }

    // Equivalence: EQH-EQUAL-RECORDS
    /// The order from [`SortingCollectionCodec::spillOrder`], with equal records where
    /// `sorted_sources` has them.
    fn codec_order(&mut self) -> Option<Vec<usize>> {
        if self.released
            || self.run_order.is_some()
            || self.checked_order.is_some()
            || self.key_order.is_some()
            || self.custom_sort.is_some()
        {
            return None;
        }
        let rows = &*self.records.make_contiguous();
        let order = C::spillOrder(rows)?;
        // A malformed permutation must never duplicate or omit data.
        let mut seen = vec![false; rows.len()];
        let complete = order.len() == rows.len()
            && order
                .iter()
                .all(|&i| i < rows.len() && !std::mem::replace(&mut seen[i], true));
        if !complete {
            return None;
        }
        let equal = |&a: &usize, &b: &usize| (self.compare)(&rows[a], &rows[b]) == 0;
        Some(java_order(&order, true, |&place| place, equal))
    }

    // Equivalence: EQH-SORTED-RUNS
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
        let sorted = match self.codec_order() {
            Some(order) => Ok(Some(order)),
            None => self.sorted_sources(),
        };
        let order = match sorted {
            Ok(order) => order,
            Err(error) => {
                // A comparator that has failed answers 0 from then on, which can look like a
                // contradiction to the sort. Its own error comes first.
                check()?;
                return Err(error.into());
            }
        };
        if self.has_failed() {
            return Ok(()); // The sort throws in Java. The caller reports it.
        }
        // The records stay in memory after an error, but only a spill that failed at its
        // first record can be repeated or read.
        let mut encoded = 0;
        if let Some(in_pool) = self.in_pool.as_ref().filter(|_| self.records.len() >= 8192) {
            let run = Arc::new(SharedRun {
                records: std::mem::take(&mut self.records).into(),
                order,
            });
            let result = check().and_then(|()| {
                let codec = &mut self.codec;
                (in_pool.write)(
                    &self.directories,
                    &run,
                    codec,
                    &in_pool.encode,
                    &mut encoded,
                )
                .map_err(|error| E::from(SortingError::from(error)))
            });
            self.released = result.is_err() && encoded > 0;
            let run = Arc::into_inner(run).expect("all jobs have ended");
            let mut records = run.records;
            if result.is_ok() {
                // Dropped here: several threads that free the records of one thread wait for
                // the lock of the allocator most of the time.
                records.clear();
            } else if let Some(order) = run.order {
                apply_order(&mut records, order);
            }
            self.records = records.into();
            self.files.push(result?);
            return Ok(());
        }
        let rows = self.records.make_contiguous();
        // On success, the run is immediately discarded. Encode by source
        // index without physically permuting the records first.
        let result = check().and_then(|()| {
            let in_order = (0..rows.len()).map(|i| &rows[order.as_ref().map_or(i, |v| v[i])]);
            Spill::write(
                &self.directories,
                in_order,
                &mut self.codec,
                SpillFormat::Temporary,
                &mut encoded,
            )
            .map_err(|error| E::from(SortingError::from(error)))
        });
        if result.is_err() {
            self.released = encoded > 0;
            if let Some(order) = order {
                apply_order(rows, order);
            }
        }
        let file = result?;
        self.files.push(file);
        self.records.clear();
        Ok(())
    }

    /// Whether a comparison has failed. What a caller of [`Self::newFallible`] gets then means
    /// nothing, and no run is written or opened for it.
    fn has_failed(&self) -> bool {
        self.failed.as_ref().is_some_and(|failed| failed())
    }

    // Equivalence: EQH-SORTED-RUNS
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
            || self.checked
            || self.has_failed()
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
        // Open every input before writing the first row, as in `Run::open`.
        let mut streams = Vec::with_capacity(self.files.len());
        for file in &self.files {
            let path = file.0.path();
            let input = File::open(path).map_err(|e| spill_error(path, e))?;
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
        let source = if self.has_failed() {
            Source::Retain(self.records.iter())
        } else if self.files.is_empty() {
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
            Source::Disk(Merged::open(
                &self.files,
                &self.codec,
                &self.compare,
                self.checked,
            )?)
        };
        Ok(SortingCollectionIterator { source })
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
        let merge = if self.has_failed() {
            None
        } else if self.files.is_empty() {
            if self.consumed {
                return Err(SortingError::IllegalStateException(Some(
                    "Cannot repeat destructive in-memory iteration.",
                )));
            }
            self.sort()?;
            None
        } else {
            let (files, codec) = (&self.files, &self.codec);
            Some(Merged::open(files, codec, self.compare, self.checked)?)
        };
        Ok(OwnedIterator {
            merge,
            records: self.records,
            _files: self.files,
        })
    }

    pub fn cleanup(&mut self) {
        self.started = true;
        self.cleaned = true;
        self.records = VecDeque::new();
        self.files.clear();
    }
}

struct OwnedIterator<T, C, F: Fn(&T, &T) -> i32> {
    // Dropped before the files are deleted.
    merge: Option<Merged<T, C, F>>,
    records: VecDeque<T>,
    _files: Vec<Spill>,
}
impl<T, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> Iterator for OwnedIterator<T, C, F> {
    type Item = Result<T, SortingError>;
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.merge {
            Some(merge) => merge.hasNext().then(|| merge.pop()),
            None => self.records.pop_front().map(Ok),
        }
    }
}
impl<T, C: SortingCollectionCodec<T>, F: Fn(&T, &T) -> i32> CloseableIterator
    for OwnedIterator<T, C, F>
{
    fn hasNext(&mut self) -> bool {
        match &self.merge {
            Some(merge) => merge.hasNext(),
            None => !self.records.is_empty(),
        }
    }
    fn close(&mut self) {
        if let Some(merge) = &mut self.merge {
            merge.close();
        }
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(None))
    }
}

enum Source<'a, T, C, F: Fn(&T, &T) -> i32> {
    Consume(&'a mut VecDeque<T>, &'a mut bool),
    Retain(std::collections::vec_deque::Iter<'a, T>),
    Disk(Merged<T, C, &'a F>),
}

pub struct SortingCollectionIterator<'a, T, C, F: Fn(&T, &T) -> i32> {
    source: Source<'a, T, C, F>,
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
            Source::Disk(merge) => merge.pop(),
        }
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(None))
    }
    pub fn close(&mut self) {
        if let Source::Disk(merge) = &mut self.source {
            merge.close();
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

#[cfg(all(test, feature = "snappy"))]
mod tests {
    use super::*;
    use std::{fs, sync::atomic::AtomicBool};

    /// Keeps the size of each `write` with the data, and fails from a given byte on.
    struct Calls(Vec<u8>, Vec<usize>, usize);
    impl Write for Calls {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.0.len() + data.len() > self.2 {
                return Err(io::Error::other("full"));
            }
            self.0.extend_from_slice(data);
            self.1.push(data.len());
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Write like `Spill::write`. Tell whether a write or only `flush` failed.
    fn compress(data: &[u8], limit: usize, pool: bool) -> (Calls, Option<&'static str>) {
        let mut calls = Calls(Vec::new(), Vec::new(), limit);
        let mut stream = TempStreamFactory
            .tryWrapTempOutputStream(&mut calls, BUFFER_SIZE)
            .unwrap();
        if pool {
            stream.use_pool();
        }
        let mut pieces = data.chunks(1009).peekable();
        let mut failure = None;
        while let Some(piece) = pieces.next().filter(|_| failure.is_none()) {
            if pieces.peek().is_none() {
                stream.leave_pool();
            }
            failure = stream.write_all(piece).err().map(|_| "write");
        }
        let failure = failure.or_else(|| stream.flush().err().map(|_| "flush"));
        drop(stream);
        (calls, failure)
    }

    /// A record that can be damaged. As for a damaged field, only the first call returns the error.
    struct Row(u32, bool, AtomicBool);
    impl Row {
        fn put(&self, out: &mut dyn Write) -> io::Result<()> {
            if self.1 && !self.2.swap(true, AtomicOrdering::Relaxed) {
                return Err(io::Error::other(format!("row {}", self.0)));
            }
            (0..=self.0 % 40).try_for_each(|_| out.write_all(&self.0.to_le_bytes()))
        }
    }
    #[derive(Clone)]
    struct Rows;
    impl SortingCollectionCodec<Row> for Rows {
        fn encode(&mut self, row: &Row, out: &mut dyn Write) -> io::Result<()> {
            row.put(out)
        }
        fn decode(&mut self, _: &mut dyn Read) -> io::Result<Option<Row>> {
            Ok(None)
        }
    }

    #[test]
    fn a_run_that_the_pool_encodes_has_the_same_bytes_and_the_same_error() {
        const N: usize = 20_000;
        let directories = [std::env::temp_dir()];
        let result = |spill: io::Result<Spill>| {
            spill
                .map(|spill| fs::read(spill.0.path()).unwrap())
                .map_err(|error| error.to_string())
        };
        let encode: EncodeAhead<Row> =
            Arc::new(|row, out| Ok(row.0 % 997 != 0 && row.put(out).map(|()| true)?));
        for damaged in [
            &[][..],
            &[0],
            &[1],
            &[63, 64],
            &[9_999, 10_050],
            &[N - 2],
            &[N - 1],
            &[N - 2, N - 1],
        ] {
            for reversed in [false, true] {
                let run = || {
                    let at = |i: usize| if reversed { N - 1 - i } else { i };
                    let row = |i| Row(i as u32, damaged.contains(&at(i)), AtomicBool::new(false));
                    SharedRun {
                        records: (0..N).map(row).collect(),
                        order: reversed.then(|| (0..N).rev().collect()),
                    }
                };
                let serial = run();
                let (mut serial_encoded, mut pool_encoded) = (0, 0);
                let expected = result(Spill::write(
                    &directories,
                    (0..N).map(|i| serial.get(i)),
                    &mut Rows,
                    SpillFormat::Temporary,
                    &mut serial_encoded,
                ));
                let run = Arc::new(run());
                let pooled = result(write_in_pool(
                    &directories,
                    &run,
                    &mut Rows,
                    &encode,
                    &mut pool_encoded,
                ));
                assert_eq!(serial_encoded > 0, pool_encoded > 0);
                assert_eq!(expected.is_err(), !damaged.is_empty());
                assert!(expected == pooled, "{damaged:?}, reversed: {reversed}");
                assert!(Arc::into_inner(run).is_some());
            }
        }
    }

    /// Everything up to the end or the first error.
    fn read(mut input: impl Read) -> (Vec<u8>, Option<String>) {
        let mut data = Vec::new();
        loop {
            let mut piece = [0; 100];
            match input.read(&mut piece) {
                Ok(0) => return (data, None),
                Ok(n) => data.extend_from_slice(&piece[..n]),
                Err(error) => return (data, Some(error.to_string())),
            }
        }
    }

    #[test]
    fn equal_records_are_ordered_like_equal_keys() {
        let mut state = 1u32;
        let mut key = || {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (state >> 16) % 40
        };
        let records: Vec<_> = (0..100_003).map(|i| (key(), i)).collect();
        let compare = |a: &(u32, i32), b: &(u32, i32)| a.0.cmp(&b.0) as i32;
        let expected = checked_order(&records, &compare).unwrap();
        assert!(projected_order(&records, &compare) == expected);
        // Without equal records there is only one order.
        let compare = |a: &(u32, i32), b: &(u32, i32)| a.cmp(b) as i32;
        let order = projected_order(&records, &compare);
        assert!(order.windows(2).all(|p| records[p[0]] < records[p[1]]));
    }

    #[derive(Clone)]
    struct Numbers;
    impl SortingCollectionCodec<u32> for Numbers {
        fn encode(&mut self, n: &u32, out: &mut dyn Write) -> io::Result<()> {
            out.write_all(&n.to_le_bytes())
        }
        fn decode(&mut self, input: &mut dyn Read) -> io::Result<Option<u32>> {
            let mut bytes = [0; 4];
            match input.read_exact(&mut bytes) {
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
                result => result.map(|()| Some(u32::from_le_bytes(bytes))),
            }
        }
    }

    /// A comparator can fail on a record from a file, even if it compares the record with itself.
    #[test]
    fn the_first_part_of_a_run_decides_which_failure_is_reported() {
        // Every comparison with a larger number fails. Threads meet them in any order.
        for good in [0, 30_000, 70_000] {
            let failure = Arc::new(OnceLock::new());
            let compare = move |a: &u32, b: &u32| match *a.max(b) {
                large if large > good => Err(large),
                _ => Ok(a.cmp(b) as i32),
            };
            let mut rows = SortingCollection::newFallible(
                Numbers,
                compare,
                failure.clone(),
                200_000,
                [std::env::temp_dir()],
            )
            .unwrap();
            for n in 0..100_000 {
                rows.add(n).unwrap();
            }
            let _ = rows.iterator();
            assert_eq!(failure.get(), Some(&(good + 1)));
        }
    }

    #[test]
    fn a_run_whose_sort_failed_is_not_written() {
        #[derive(Clone)]
        struct Unused;
        impl SortingCollectionCodec<u32> for Unused {
            fn encode(&mut self, _: &u32, _: &mut dyn Write) -> io::Result<()> {
                panic!("a record is encoded")
            }
            fn decode(&mut self, _: &mut dyn Read) -> io::Result<Option<u32>> {
                panic!("a record is decoded")
            }
        }
        let failure = Arc::new(OnceLock::new());
        let compare = |a: &u32, _: &u32| Err(*a);
        let temporary = [std::env::temp_dir()];
        let mut rows =
            SortingCollection::newFallible(Unused, compare, failure.clone(), 5, temporary).unwrap();
        for n in 0..6 {
            assert!(failure.get().is_none());
            rows.add(n).unwrap();
        }
        assert!(failure.get().is_some());
    }

    #[test]
    fn runs_are_not_opened_if_the_last_sort_failed() {
        #[derive(Clone)]
        struct Written;
        impl SortingCollectionCodec<u32> for Written {
            fn encode(&mut self, _: &u32, output: &mut dyn Write) -> io::Result<()> {
                output.write_all(b"x")
            }
            fn decode(&mut self, _: &mut dyn Read) -> io::Result<Option<u32>> {
                panic!("a record is decoded")
            }
        }
        for owned in [false, true] {
            let failure = Arc::new(OnceLock::new());
            let compare = |a: &u32, b: &u32| if *a < 5 { Ok(a.cmp(b) as i32) } else { Err(*a) };
            let temporary = [std::env::temp_dir()];
            let mut rows =
                SortingCollection::newFallible(Written, compare, failure.clone(), 5, temporary)
                    .unwrap();
            for n in 0..8 {
                rows.add(n).unwrap();
            }
            assert!(failure.get().is_none());
            if owned {
                assert_eq!(rows.intoOwnedIterator().unwrap().count(), 0);
            } else {
                assert_eq!(rows.iterator().unwrap().count(), 0);
            }
            assert!(failure.get().is_some());
        }
    }

    #[test]
    fn a_merge_compares_a_record_with_itself_when_a_tree_set_does() {
        let alone = |length: u32, limit: i32, step: u32, tree: bool| {
            let log = std::sync::Mutex::new(Vec::new());
            let compare = |a: &u32, b: &u32| {
                if a == b {
                    log.lock().unwrap().push(*a);
                }
                a.cmp(b) as i32
            };
            let mut rows = SortingCollection::newInstance(Numbers, compare, limit).unwrap();
            if tree {
                rows = rows.withJava17RunSort();
            }
            for i in 0..length {
                rows.add(i * step % length).unwrap();
            }
            rows.doneAdding().unwrap();
            log.lock().unwrap().clear();
            let mut steps = Vec::new();
            let mut iterator = rows.iterator().unwrap();
            loop {
                steps.push(std::mem::take(&mut *log.lock().unwrap()));
                match iterator.next() {
                    Some(row) => assert_eq!(row.unwrap() as usize, steps.len() - 1),
                    None => return steps,
                }
            }
        };
        let mut last_run = 0;
        for length in [7, 11, 13, 17] {
            for limit in 1..6 {
                for step in 1..6 {
                    let steps = alone(length, limit, step, false);
                    assert_eq!(steps, alone(length, limit, step, true));
                    assert_eq!(steps[0].len(), 1);
                    last_run += steps[1..].concat().len();
                }
            }
        }
        assert_eq!(last_run, 15);
    }

    /// Without the comparison, a malformed tag of a record with a unique name stays unseen.
    #[test]
    fn a_record_that_enters_an_empty_tree_is_compared_with_itself() {
        let log = std::cell::RefCell::new(Vec::new());
        let compare = |a: &u32, b: &u32| {
            if std::ptr::eq(a, b) {
                log.borrow_mut().push(*a);
            }
            a.cmp(b) as i32
        };
        let mut rows = SortingCollection::newInstance(Numbers, compare, 2).unwrap();
        for n in [3, 4, 1, 2] {
            rows.add(n).unwrap();
        }
        let order: Result<Vec<_>, _> = rows.iterator().unwrap().collect();
        assert_eq!(order.unwrap(), [1, 2, 3, 4]);
        assert_eq!(*log.borrow(), [3, 4]);
    }

    /// Numbers that are compared modulo 50, with or without an order of the codec.
    #[derive(Clone)]
    struct Ordered50<const KIND: u8>;
    impl<const KIND: u8> SortingCollectionCodec<u32> for Ordered50<KIND> {
        fn spillOrder(rows: &[u32]) -> Option<Vec<usize>> {
            let mut order: Vec<_> = (0..rows.len()).collect();
            order.sort_by_key(|&i| rows[i] % 50);
            match KIND {
                0 => return None,
                1 => {}
                2 => order[1] = order[0],
                3 => order.truncate(rows.len() - 1),
                _ => order[0] = rows.len(),
            }
            Some(order)
        }
        fn encode(&mut self, n: &u32, out: &mut dyn Write) -> io::Result<()> {
            Numbers.encode(n, out)
        }
        fn decode(&mut self, input: &mut dyn Read) -> io::Result<Option<u32>> {
            Numbers.decode(input)
        }
    }

    #[test]
    fn an_order_of_the_codec_leaves_equal_records_where_the_comparator_does() {
        fn sorted<const KIND: u8>(length: u32) -> Vec<u32> {
            let compare = |a: &u32, b: &u32| (a % 50).cmp(&(b % 50)) as i32;
            let mut rows =
                SortingCollection::newInstance(Ordered50::<KIND>, compare, i32::MAX - 32).unwrap();
            for n in 0..length {
                rows.add(n.wrapping_mul(2_654_435_761) >> 8).unwrap();
            }
            rows.spillToDisk().unwrap();
            rows.iterator().unwrap().map(Result::unwrap).collect()
        }
        for length in [100, 8192, 8193, 70_001] {
            let expected = sorted::<0>(length);
            assert!(sorted::<1>(length) == expected);
            // A malformed permutation is not used.
            assert!(sorted::<2>(length) == expected);
            assert!(sorted::<3>(length) == expected);
            assert!(sorted::<4>(length) == expected);
        }
    }

    /// Lines, so that a run can be replayed without its codec.
    #[derive(Clone)]
    struct Lines;
    impl SortingCollectionCodec<u32> for Lines {
        fn encode(&mut self, n: &u32, out: &mut dyn Write) -> io::Result<()> {
            writeln!(out, "{n}")
        }
        fn decode(&mut self, _: &mut dyn Read) -> io::Result<Option<u32>> {
            unreachable!("the runs are replayed")
        }
    }

    #[test]
    fn runs_can_be_replayed_in_the_order_of_their_creation() {
        let compare = |a: &u32, b: &u32| a.cmp(b) as i32;
        let filled = || {
            let mut rows = SortingCollection::newInstance(Lines, compare, 3).unwrap();
            for n in [2, 1, 3, 6, 5, 4, 7] {
                rows.add(n).unwrap();
            }
            rows
        };
        let read = |seen: &mut Vec<String>, spill: &mut OrderedSpill<'_>, lines: usize| {
            for _ in 0..lines {
                let mut line = String::new();
                if spill.read_line(&mut line)? == 0 {
                    break;
                }
                seen.push(line);
            }
            Ok(true)
        };
        let mut rows = filled();
        let all = |seen: &mut Vec<String>, _: &mut Lines, spill: &mut OrderedSpill<'_>| {
            read(seen, spill, usize::MAX)
        };
        // Records can still come.
        assert!(!rows.try_replay_ordered_runs(|_| Some(vec![]), all).unwrap());
        rows.doneAdding().unwrap();
        // The encoder declines, then the visitor before it has read anything.
        assert!(!rows.try_replay_ordered_runs(|_| None, all).unwrap());
        let decline = |_: &mut (), _: &mut Lines, _: &mut OrderedSpill<'_>| Ok(false);
        assert!(!rows.try_replay_ordered_runs(|_| Some(()), decline).unwrap());
        let mut seen = Vec::new();
        assert!(rows
            .try_replay_ordered_runs(
                |_| Some(&mut seen),
                |seen, codec, spill| { all(seen, codec, spill) }
            )
            .unwrap());
        assert_eq!(seen.concat(), "1\n2\n3\n4\n5\n6\n7\n");
        // Only once.
        assert!(!rows.try_replay_ordered_runs(|_| Some(vec![]), all).unwrap());
        // A visitor must take a whole run.
        let mut rows = filled();
        rows.doneAdding().unwrap();
        let part = |seen: &mut Vec<String>, _: &mut Lines, spill: &mut OrderedSpill<'_>| {
            read(seen, spill, 2)
        };
        let error = rows.try_replay_ordered_runs(|_| Some(vec![]), part);
        assert_eq!(
            error.unwrap_err().to_string(),
            "Unconsumed bytes in a sorted run"
        );
    }

    #[test]
    fn keys_sort_a_run_like_the_comparator() {
        let compare = |a: &u32, b: &u32| (a % 50).cmp(&(b % 50)) as i32;
        for length in [100, 8192, 8193, 70_001] {
            let mut sorted = Vec::new();
            // Without a key, with one, and with one that a record in the middle lacks.
            for (keyed, missing) in [(false, 0), (true, u32::MAX), (true, length / 2)] {
                let mut rows =
                    SortingCollection::newInstance(Numbers, compare, i32::MAX - 32).unwrap();
                if keyed {
                    rows.sort_runs_by_key(move |n| (*n != missing).then_some(n % 50));
                }
                for n in 0..length {
                    rows.add(n).unwrap();
                }
                let rows: Result<Vec<_>, _> = rows.iterator().unwrap().collect();
                sorted.push(rows.unwrap());
            }
            assert!(sorted[1] == sorted[0] && sorted[2] == sorted[0], "{length}");
        }
    }

    #[test]
    fn the_pool_does_not_change_a_spill_file_or_what_is_read_from_it() {
        let path = std::env::temp_dir().join(format!("spill-{}", std::process::id()));
        let open = || {
            TempStreamFactory
                .tryWrapTempInputStream(File::open(&path).unwrap(), BUFFER_SIZE)
                .unwrap()
        };
        for size in [0, 1000, 32768, 262_144, 262_145, 1 << 20, 3_000_000] {
            let data: Vec<_> = (0..size as u32)
                .map(|i| i.wrapping_mul(i >> 9) as u8)
                .collect();
            let (calls, _) = compress(&data, usize::MAX, false);
            let (pooled, _) = compress(&data, usize::MAX, true);
            assert!(calls.0 == pooled.0 && calls.1 == pooled.1);
            for back in (1..calls.0.len()).step_by(20_011) {
                let limit = calls.0.len() - back;
                let (short, failure) = compress(&data, limit, false);
                let (pooled, same) = compress(&data, limit, true);
                assert!(
                    failure.is_some() && failure == same,
                    "{failure:?}, {same:?}"
                );
                assert!(short.0 == pooled.0 && short.1 == pooled.1);
            }
            // The whole file, and copies that are damaged or end early.
            let mut copies = vec![calls.0.clone()];
            for at in [calls.0.len() / 2, calls.0.len() * 9 / 10] {
                copies.push(calls.0[..at].to_vec());
                let mut damaged = calls.0.clone();
                damaged[at] ^= 0x55;
                copies.push(damaged);
            }
            for copy in copies.iter().filter(|copy| copy.len() > 16) {
                fs::write(&path, copy).unwrap();
                let expected = read(open());
                for size in [READ_AHEAD, READ_AHEAD / 4, 1000] {
                    assert!(read(ReadAhead::new(open(), size)) == expected);
                }
            }
        }
        fs::remove_file(path).unwrap();
    }
}
