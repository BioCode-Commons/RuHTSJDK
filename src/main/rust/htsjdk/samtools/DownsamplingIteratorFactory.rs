/*
 * The MIT License
 *
 * Copyright (c) 2015 Tim Fennell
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

//! Select a template sampler for a record iterator, borrowed reader or
//! local file. File iteration uses a bounded channel to keep the reader
//! and its borrowing iterator together on one native thread.
#![allow(non_snake_case)]

use super::{
    downsampling_iterator::illegal_argument,
    high_accuracy_downsampling_iterator::{PackedChunk, RecordChunk},
    util::{CloseableIterator, IteratorError},
    ChainedDownsamplingIterator, ConstantMemoryDownsamplingIterator, DownsamplingIterator,
    HighAccuracyDownsamplingIterator, SAMException, SAMRecord, SamInputResource, SamReadIterator,
    SamReader, SamReaderError, SamReaderFactory,
};
use std::{
    borrow::Borrow,
    cell::RefCell,
    fmt,
    fs::File,
    path::Path,
    rc::Rc,
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
};

type Sampler<'a, T> =
    Box<dyn DownsamplingIterator<Record = T, Item = Result<T, SAMException>> + 'a>;
/// The error of a reader with its class, or a message without one.
type RowError = Box<dyn std::error::Error>;
type Failure = Rc<RefCell<Option<RowError>>>;

pub struct DownsamplingIteratorFactory;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum DownsamplingStrategy {
    HighAccuracy,
    ConstantMemory,
    Chained,
}
impl DownsamplingStrategy {
    pub const fn values() -> &'static [Self] {
        &[Self::HighAccuracy, Self::ConstantMemory, Self::Chained]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::HighAccuracy => "HighAccuracy",
            Self::ConstantMemory => "ConstantMemory",
            Self::Chained => "Chained",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .iter()
            .copied()
            .find(|s| s.name() == name)
            .ok_or_else(|| {
                format!(
                    "No enum constant htsjdk.samtools.DownsamplingIteratorFactory.Strategy.{name}"
                )
            })
    }
    pub const fn getDescription(self) -> &'static str {
        match self {
            Self::HighAccuracy => DownsamplingIteratorFactory::HIGH_ACCURACY_DESCRIPTION,
            Self::ConstantMemory => DownsamplingIteratorFactory::CONSTANT_MEMORY_DESCRPTION,
            Self::Chained => DownsamplingIteratorFactory::CHAINED_DESCRIPTION,
        }
    }
}
impl fmt::Display for DownsamplingStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl DownsamplingIteratorFactory {
    pub const HIGH_ACCURACY_DESCRIPTION: &'static str = concat!(
        "Attempts (but does not guarantee) to provide accuracy up to a specified limit. Accuracy is defined as emitting ",
        "a proportion of reads as close to the requested proportion as possible. In order to do so this strategy requires ",
        "memory that is proportional to the number of template names in the incoming stream of reads, and will thus require ",
        "large amounts of memory when running on large input files.",
    );
    pub const CONSTANT_MEMORY_DESCRPTION: &'static str = concat!(
        "Downsamples a stream or file of SAMRecords using a hash-projection strategy such that it can run in constant memory. ",
        "The downsampling is stochastic, and therefore the actual retained proportion will vary around the requested proportion. Due ",
        "to working in fixed memory this strategy is good for large inputs, and due to the stochastic nature the accuracy of this strategy ",
        "is highest with a high number of output records, and diminishes at low output volumes.",
    );
    pub const CHAINED_DESCRIPTION: &'static str = concat!(
        "Attempts to provide a compromise strategy that offers some of the advantages of both the ConstantMemory and HighAccuracy strategies. ",
        "Uses a ConstantMemory strategy to downsample the incoming stream to approximately the desired proportion, and then a HighAccuracy ",
        "strategy to finish. Works in a single pass, and will provide accuracy close to (but often not as good as) HighAccuracy while requiring ",
        "memory proportional to the set of reads emitted from the ConstantMemory strategy to the HighAccuracy strategy. Works well when downsampling ",
        "large inputs to small proportions (e.g. downsampling hundreds of millions of reads and retaining only 2%. Should be accurate 99.9% of the time ",
        "when the input contains more than 50,000 templates (read names). For smaller inputs, HighAccuracy is recommended instead.",
    );
    pub fn make<'a, I, T>(
        iterator: I,
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<Sampler<'a, T>, SAMException>
    where
        I: Iterator<Item = T> + 'a,
        T: Borrow<SAMRecord> + 'a,
    {
        Self::makeNullable(Some(iterator), strategy, proportion, accuracy, seed)
    }

    pub fn makeNullable<'a, I, T>(
        iterator: Option<I>,
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<Sampler<'a, T>, SAMException>
    where
        I: Iterator<Item = T> + 'a,
        T: Borrow<SAMRecord> + 'a,
    {
        Self::with_chunk::<_, _, Vec<Option<T>>>(iterator, strategy, proportion, accuracy, seed)
    }

    /// `make`, where HighAccuracy keeps its records in `C`.
    fn with_chunk<'a, I, T, C>(
        iterator: Option<I>,
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<Sampler<'a, T>, SAMException>
    where
        I: Iterator<Item = T> + 'a,
        T: Borrow<SAMRecord> + 'a,
        C: RecordChunk<T> + 'a,
    {
        let strategy = strategy
            .into()
            .ok_or_else(|| illegal_argument("strategy may not be null"))?;
        let input = iterator.ok_or_else(|| illegal_argument("iterator may not be null"))?;
        if proportion < 0.0 {
            return Err(illegal_argument("proportion must be greater than 0"));
        }
        if proportion > 1.0 {
            return Err(illegal_argument("proportion must be less than 1"));
        }
        match strategy {
            DownsamplingStrategy::HighAccuracy => {
                let mut it =
                    HighAccuracyDownsamplingIterator::<_, C>::with_chunk(input, proportion, seed)?;
                it.setTargetAccuracy(accuracy)?;
                Ok(Box::new(it))
            }
            DownsamplingStrategy::ConstantMemory => Ok(Box::new(
                ConstantMemoryDownsamplingIterator::new(input, proportion, seed)?,
            )),
            DownsamplingStrategy::Chained => {
                let mut it = ChainedDownsamplingIterator::new(input, proportion, seed)?;
                it.setTargetAccuracy(accuracy)?;
                Ok(Box::new(it))
            }
        }
    }

    pub fn makeReader<'a, 'r>(
        reader: &'a mut (impl SamReader<'r> + ?Sized),
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<ReaderDownsamplingIterator<'a>, RowError> {
        let strategy = strategy.into();
        let records = reader.iterator()?;
        let rows = Rows { records, strategy };
        ReaderDownsamplingIterator::new(rows, strategy, proportion, accuracy, seed)
    }

    pub fn makeFile(
        path: impl AsRef<Path>,
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<ReaderDownsamplingIterator<'static>, RowError> {
        Self::makeFileNullable(Some(path.as_ref()), strategy, proportion, accuracy, seed)
    }
    pub fn makeFileNullable(
        path: Option<&Path>,
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<ReaderDownsamplingIterator<'static>, RowError> {
        let path = path.ok_or("Cannot check readability of null file.")?;
        let url = || {
            SamInputResource::ofPath(path).data().asUrl().map_or_else(
                || path.display().to_string(),
                |s| s.replacen("file:", "file://", 1),
            )
        };
        if !path.exists() {
            return Err(format!("Cannot read non-existent file: {}", url()).into());
        }
        if path.is_dir() {
            return Err(format!("Cannot read file because it is a directory: {}", url()).into());
        }
        if File::open(path).is_err() {
            return Err(format!("File exists but is not readable: {}", url()).into());
        }
        let strategy = strategy.into();
        let rows = FileRows::open(path, strategy)?;
        ReaderDownsamplingIterator::new(rows, strategy, proportion, accuracy, seed)
    }
}

/// Adapter for fallible inputs. A sampler reads plain records, whereas a
/// reader may report a path, record number and text.
/// tryHasNext exposes errors from lookahead. Iterator::next returns them as
/// an error item. A failed reader stops the adapter.
pub struct ReaderDownsamplingIterator<'a> {
    inner: Sampler<'a, SAMRecord>,
    failure: Failure,
    stopped: bool,
}

impl<'a> ReaderDownsamplingIterator<'a> {
    fn new<E: Into<RowError>>(
        mut rows: impl Iterator<Item = Result<Row<E>, E>> + 'a,
        strategy: Option<DownsamplingStrategy>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<Self, RowError> {
        let failure = Failure::default();
        let status = failure.clone();
        let mut failed = false;
        let input = std::iter::from_fn(move || {
            if failed {
                return None;
            }
            let (record, error) = match rows.next()? {
                Ok(row) => (Some(row.record), row.behind),
                Err(error) => (None, Some(error)),
            };
            if error.is_some() {
                *status.borrow_mut() = error.map(Into::into);
                failed = true;
            }
            record
        });
        let inner = DownsamplingIteratorFactory::with_chunk::<_, _, PackedChunk>(
            Some(input),
            strategy,
            proportion,
            accuracy,
            seed,
        );
        if let Some(e) = failure.borrow_mut().take() {
            return Err(e);
        }
        Ok(Self {
            inner: inner?,
            failure,
            stopped: false,
        })
    }
    fn check(&mut self) -> Result<(), RowError> {
        if let Some(error) = self.failure.borrow_mut().take() {
            self.stopped = true;
            return Err(error);
        }
        Ok(())
    }
    pub fn tryHasNext(&mut self) -> Result<bool, RowError> {
        let has = !self.stopped && self.inner.hasNext();
        self.check()?;
        Ok(has)
    }
    pub fn nextRecord(&mut self) -> Result<Option<SAMRecord>, RowError> {
        if self.stopped {
            return Ok(None);
        }
        let next = self.inner.nextRecord();
        self.check()?;
        Ok(next?)
    }
    pub fn getSeenCount(&self) -> i64 {
        self.inner.getSeenCount()
    }
    pub fn getAcceptedCount(&self) -> i64 {
        self.inner.getAcceptedCount()
    }
    pub fn getDiscardedCount(&self) -> i64 {
        self.inner.getDiscardedCount()
    }
    pub fn getAcceptedFraction(&self) -> f64 {
        self.inner.getAcceptedFraction()
    }
    pub fn getDiscardedFraction(&self) -> f64 {
        self.inner.getDiscardedFraction()
    }
    pub fn getTargetProportion(&self) -> f64 {
        self.inner.getTargetProportion()
    }
    pub fn isHigherAccuracy(&self) -> bool {
        self.inner.isHigherAccuracy()
    }
    pub fn resetStatistics(&mut self) {
        self.inner.resetStatistics();
    }
}
impl Iterator for ReaderDownsamplingIterator<'_> {
    type Item = Result<SAMRecord, RowError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.hasNext() {
            self.nextRecord().transpose()
        } else {
            None
        }
    }
}
impl CloseableIterator for ReaderDownsamplingIterator<'_> {
    fn hasNext(&mut self) -> bool {
        !self.stopped && (self.inner.hasNext() || self.failure.as_ref().borrow().is_some())
    }
    fn close(&mut self) {
        self.inner.close();
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        self.inner.remove()
    }
}

struct Row<E> {
    record: SAMRecord,
    /// The error of the question whether another record follows.
    behind: Option<E>,
}

// Equivalence: EQH-PACKED-CHUNK
/// The records of a reader. HighAccuracy asks for another record as soon as it has one, before it
/// sees that its chunk is full. If the question fails, HTSJDK loses the full chunk too.
struct Rows<'r> {
    records: SamReadIterator<'r>,
    strategy: Option<DownsamplingStrategy>,
}
impl Iterator for Rows<'_> {
    type Item = Result<Row<SamReaderError>, SamReaderError>;
    fn next(&mut self) -> Option<Self::Item> {
        let record = match self.records.next()? {
            Ok(record) => record,
            Err(e) => return Some(Err(e)),
        };
        let mut behind = None;
        if self.strategy == Some(DownsamplingStrategy::HighAccuracy) {
            behind = self.records.try_has_next().err();
        }
        Some(Ok(Row { record, behind }))
    }
}

struct FileRows {
    records: Option<Receiver<Result<Row<String>, String>>>,
    worker: Option<JoinHandle<()>>,
}
impl FileRows {
    fn open(path: &Path, strategy: Option<DownsamplingStrategy>) -> Result<Self, String> {
        let path = path.to_path_buf();
        let (send, records) = mpsc::sync_channel(32);
        let (ready, start) = mpsc::sync_channel(0);
        let worker = thread::Builder::new()
            .spawn(move || {
                let mut started = false;
                let result: Result<(), String> = (|| {
                    let mut reader = SamReaderFactory::makeDefault()
                        .open(path)
                        .map_err(|e| e.to_string())?;
                    {
                        let records = reader.iterator().map_err(|e| e.to_string())?;
                        if ready.send(Ok(())).is_err() {
                            return Ok(());
                        }
                        started = true;
                        for item in (Rows { records, strategy }) {
                            let item = item.map_err(|e| e.to_string()).map(|row| Row {
                                record: row.record,
                                behind: row.behind.map(|e| e.to_string()),
                            });
                            let failed = !matches!(&item, Ok(row) if row.behind.is_none());
                            if send.send(item).is_err() || failed {
                                break;
                            }
                        }
                    }
                    let _ = reader.close();
                    Ok(())
                })();
                if !started {
                    if let Err(e) = result {
                        let _ = ready.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let rows = Self {
            records: Some(records),
            worker: Some(worker),
        };
        start.recv().map_err(|e| e.to_string())??;
        Ok(rows)
    }
}
impl Iterator for FileRows {
    type Item = Result<Row<String>, String>;
    fn next(&mut self) -> Option<Self::Item> {
        match self.records.as_ref()?.recv() {
            Ok(item) => Some(item),
            Err(_) => {
                self.records = None;
                if self
                    .worker
                    .take()
                    .is_some_and(|worker| worker.join().is_err())
                {
                    Some(Err("SAM reader thread failed".into()))
                } else {
                    None
                }
            }
        }
    }
}
impl Drop for FileRows {
    fn drop(&mut self) {
        self.records = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DownsamplingStrategy::{Chained, ConstantMemory, HighAccuracy};
    use super::*;
    use crate::htsjdk::samtools::{
        cram_file_reader::tests::cram, util::BlockCompressedOutputStream, ValidationStringency,
    };

    #[test]
    fn a_full_chunk_is_lost_with_the_container_behind_it_like_in_htsjdk() {
        // The third container breaks off. The last container of a file has 38 bytes.
        let third = cram(20).len() - 38;
        let file = &cram(50)[..third + 20];
        // What HTSJDK 5.0.0 returns before its exception.
        for (strategy, chunk, expected) in [
            (HighAccuracy, 5, "r0 r1 r2 r3 r5 r6 r7 r8 r9 r10 r11 r12"),
            (HighAccuracy, 10, "r0 r1 r2 r3 r4 r5 r6 r7"),
            (HighAccuracy, 15, "r0 r1 r2 r3 r5 r6 r7 r9 r10 r11 r12 r13"),
            (HighAccuracy, 20, ""),
            (HighAccuracy, 25, ""),
            (
                ConstantMemory,
                10,
                "r0 r1 r2 r3 r4 r5 r6 r7 r8 r9 r10 r12 r13 r14 r16 r17 r18",
            ),
            (Chained, 5, "r0 r1 r2 r3 r5 r6 r7 r8 r9 r10 r12 r13 r14"),
            (Chained, 10, "r0 r1 r2 r3 r4 r5 r6 r7"),
            (Chained, 15, "r0 r1 r2 r3 r4 r5 r6 r7 r8 r9 r10 r12 r13 r14"),
            (Chained, 20, ""),
        ] {
            let accuracy = 1.0 / f64::from(chunk);
            let mut reader = SamReaderFactory::makeDefault()
                .setValidationStringency(ValidationStringency::SILENT)
                .openResource(SamInputResource::ofInputStream(file))
                .unwrap();
            let sampler =
                DownsamplingIteratorFactory::makeReader(&mut reader, strategy, 0.9, accuracy, 1);
            let mut found = Vec::new();
            let mut failures = 0;
            for record in sampler.unwrap() {
                match record {
                    Ok(record) => found.push(record.getReadName().unwrap().to_owned()),
                    Err(_) => failures += 1,
                }
            }
            let found = (found.join(" "), failures);
            assert_eq!(found, (expected.to_owned(), 1), "{strategy} {chunk}");
        }
    }

    /// A BAM file with the unmapped records r0, r1 and so on. One has a name of length 0.
    fn bam(records: usize, damaged: usize) -> Vec<u8> {
        let mut file = Vec::new();
        let mut out = BlockCompressedOutputStream::new(&mut file, None).unwrap();
        out.write(b"BAM\x01\0\0\0\0\0\0\0\0").unwrap();
        for i in 0..records {
            let name = if i == damaged {
                String::new()
            } else {
                format!("r{i}\0")
            };
            let numbers = [
                32 + name.len() as i32,
                -1,
                -1,
                name.len() as i32 | 4680 << 16,
                4 << 16,
                0,
                -1,
                -1,
                0,
            ];
            out.write(&numbers.map(i32::to_le_bytes).concat()).unwrap();
            out.write(name.as_bytes()).unwrap();
        }
        out.close().unwrap();
        drop(out);
        file
    }

    #[test]
    fn a_name_that_cannot_be_read_fails_like_in_htsjdk() {
        // What HTSJDK 5.0.0 returns for the records alone if the caller goes on after an exception,
        // and the numbers of seen and accepted records. The sign ! is an exception, and ? is the
        // record with the damaged name.
        for (damaged, strategy, chunk, expected, seen, accepted) in [
            (
                0,
                HighAccuracy,
                5,
                "! r1 r2 r3 r6 r7 r9 r10 r11 r13 r14 r16 r17 r18 r20 r21 r22 r25 r26 r27 r28 r30 \
                 r31 r33 r35 r36 r37 r38",
                39,
                27,
            ),
            (0, ConstantMemory, 5, "not made", 0, 0),
            (0, Chained, 5, "not made", 0, 0),
            (
                10,
                HighAccuracy,
                5,
                "r1 r2 r3 r5 r6 r7 ! r11 r13 r14 r16 r17 r18 r20 r21 r22 r25 r26 r27 r28 r30 r31 \
                 r33 r35 r36 r37 r38",
                39,
                27,
            ),
            (
                10,
                ConstantMemory,
                10,
                "r0 r1 r3 r5 r7 r8 ! ? r12 r14 r16 r17 r18 r19 r21 r22 r24 r26 r29 r30 r31 r33 \
                 r35 r36 r37 r38 r39",
                40,
                27,
            ),
            (
                10,
                Chained,
                5,
                "r0 r1 r3 r5 ! ! r12 r14 r16 r17 r19 r21 r22 r24 r26 r29 r30 r31 r33 r35 r36 r39",
                36,
                21,
            ),
            (
                10,
                Chained,
                10,
                "! ! r12 r14 r16 r17 r18 r19 r21 r22 r24 r26 r29 r30 r31 r33 r35 r37 r38",
                28,
                17,
            ),
            (
                27,
                HighAccuracy,
                10,
                "r0 r2 r3 r4 r5 r6 r7 r11 r12 r13 r14 r16 r17 ! r28 r30 r31 r33 r35 r36 r37 r39",
                32,
                22,
            ),
            (
                27,
                Chained,
                10,
                "r0 r1 r3 r5 r7 r8 r9 r10 r12 ! ! r29 r30 r31 r33 r35 r37 r38",
                27,
                17,
            ),
        ] {
            let file = bam(40, damaged);
            let open = || {
                let mut factory = SamReaderFactory::makeDefault();
                factory.setValidationStringency(ValidationStringency::SILENT);
                let input = SamInputResource::ofInputStream(&file[..]);
                factory.openResource(input).unwrap()
            };
            let accuracy = 1.0 / f64::from(chunk);
            let what = format!("{damaged} {strategy} {chunk}");
            let sign = |record: Result<SAMRecord, String>| match record {
                Ok(record) => record.getReadName().unwrap_or("?").to_owned(),
                Err(error) => {
                    assert!(error.contains("offset 0, count -1, length 0"), "{error}");
                    "!".to_owned()
                }
            };

            let mut reader = open();
            let records = reader.iterator().unwrap().map(Result::unwrap);
            let alone = DownsamplingIteratorFactory::make(records, strategy, 0.7, accuracy, 1);
            let mut reader = open();
            let whole =
                DownsamplingIteratorFactory::makeReader(&mut reader, strategy, 0.7, accuracy, 1);
            let (Ok(mut alone), Ok(whole)) = (alone, whole) else {
                assert_eq!("not made", expected, "{what}");
                continue;
            };
            let mut found = Vec::new();
            while alone.hasNext() {
                let record = alone.nextRecord().map(Option::unwrap);
                found.push(sign(record.map_err(|e| e.to_string())));
            }
            assert_eq!(found.join(" "), expected, "{what}");
            let counts = (alone.getSeenCount(), alone.getAcceptedCount());
            assert_eq!(counts, (seen, accepted), "{what}");
            let found: Vec<_> = whole.map(|r| sign(r.map_err(|e| e.to_string()))).collect();
            assert_eq!(found.join(" "), expected, "{what}");
        }
    }
}
