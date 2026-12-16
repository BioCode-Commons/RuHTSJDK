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
    util::{CloseableIterator, IteratorError},
    ChainedDownsamplingIterator, ConstantMemoryDownsamplingIterator, DownsamplingIterator,
    HighAccuracyDownsamplingIterator, SAMRecord, SamInputResource, SamReader, SamReaderFactory,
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
    Box<dyn DownsamplingIterator<Record = T, Item = Result<T, &'static str>> + 'a>;
type Failure = Rc<RefCell<Option<String>>>;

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
    ) -> Result<Sampler<'a, T>, &'static str>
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
    ) -> Result<Sampler<'a, T>, &'static str>
    where
        I: Iterator<Item = T> + 'a,
        T: Borrow<SAMRecord> + 'a,
    {
        let strategy = strategy.into().ok_or("strategy may not be null")?;
        let input = iterator.ok_or("iterator may not be null")?;
        if proportion < 0.0 {
            return Err("proportion must be greater than 0");
        }
        if proportion > 1.0 {
            return Err("proportion must be less than 1");
        }
        match strategy {
            DownsamplingStrategy::HighAccuracy => {
                let mut it = HighAccuracyDownsamplingIterator::new(input, proportion, seed)?;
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
    ) -> Result<ReaderDownsamplingIterator<'a>, String> {
        let iterator = reader.iterator().map_err(|e| e.to_string())?;
        ReaderDownsamplingIterator::new(iterator, strategy.into(), proportion, accuracy, seed)
    }

    pub fn makeFile(
        path: impl AsRef<Path>,
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<ReaderDownsamplingIterator<'static>, String> {
        Self::makeFileNullable(Some(path.as_ref()), strategy, proportion, accuracy, seed)
    }
    pub fn makeFileNullable(
        path: Option<&Path>,
        strategy: impl Into<Option<DownsamplingStrategy>>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<ReaderDownsamplingIterator<'static>, String> {
        let path = path.ok_or("Cannot check readability of null file.")?;
        let url = || {
            SamInputResource::ofPath(path).data().asUrl().map_or_else(
                || path.display().to_string(),
                |s| s.replacen("file:", "file://", 1),
            )
        };
        if !path.exists() {
            return Err(format!("Cannot read non-existent file: {}", url()));
        }
        if path.is_dir() {
            return Err(format!(
                "Cannot read file because it is a directory: {}",
                url()
            ));
        }
        if File::open(path).is_err() {
            return Err(format!("File exists but is not readable: {}", url()));
        }
        let rows = FileRows::open(path)?;
        ReaderDownsamplingIterator::new(rows, strategy.into(), proportion, accuracy, seed)
    }
}

/// Adapter for fallible inputs. The existing sampler interface uses static
/// diagnostics, whereas a reader may report a path, record number and text.
/// tryHasNext exposes errors from lookahead. Iterator::next returns them as
/// an error item. A failed reader stops the adapter.
pub struct ReaderDownsamplingIterator<'a> {
    inner: Sampler<'a, SAMRecord>,
    failure: Failure,
    stopped: bool,
}

impl<'a> ReaderDownsamplingIterator<'a> {
    fn new<E: fmt::Display>(
        mut rows: impl Iterator<Item = Result<SAMRecord, E>> + 'a,
        strategy: Option<DownsamplingStrategy>,
        proportion: f64,
        accuracy: f64,
        seed: i32,
    ) -> Result<Self, String> {
        let failure = Failure::default();
        let status = failure.clone();
        let mut failed = false;
        let input = std::iter::from_fn(move || {
            if failed {
                return None;
            }
            match rows.next()? {
                Ok(record) => Some(record),
                Err(error) => {
                    *status.borrow_mut() = Some(error.to_string());
                    failed = true;
                    None
                }
            }
        });
        let inner = DownsamplingIteratorFactory::make(input, strategy, proportion, accuracy, seed);
        if let Some(e) = failure.borrow_mut().take() {
            return Err(e);
        }
        Ok(Self {
            inner: inner?,
            failure,
            stopped: false,
        })
    }
    fn check(&mut self) -> Result<(), String> {
        if let Some(error) = self.failure.borrow_mut().take() {
            self.stopped = true;
            return Err(error);
        }
        Ok(())
    }
    pub fn tryHasNext(&mut self) -> Result<bool, String> {
        let has = !self.stopped && self.inner.hasNext();
        self.check()?;
        Ok(has)
    }
    pub fn nextRecord(&mut self) -> Result<Option<SAMRecord>, String> {
        if self.stopped {
            return Ok(None);
        }
        let next = self.inner.nextRecord();
        self.check()?;
        next.map_err(str::to_owned)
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
    type Item = Result<SAMRecord, String>;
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

struct FileRows {
    records: Option<Receiver<Result<SAMRecord, String>>>,
    worker: Option<JoinHandle<()>>,
}
impl FileRows {
    fn open(path: &Path) -> Result<Self, String> {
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
                        let rows = reader.iterator().map_err(|e| e.to_string())?;
                        if ready.send(Ok(())).is_err() {
                            return Ok(());
                        }
                        started = true;
                        for item in rows {
                            let failed = item.is_err();
                            if send.send(item.map_err(|e| e.to_string())).is_err() || failed {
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
    type Item = Result<SAMRecord, String>;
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
