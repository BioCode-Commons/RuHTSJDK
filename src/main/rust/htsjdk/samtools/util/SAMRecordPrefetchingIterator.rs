//! Read ahead on a dedicated worker, budgeting queued records by base count.
//!
//! Like PeekableIterator, construction fetches the first item synchronously.
//! Advancing that lookahead can fail before the pending item is enqueued.
//! Errors therefore precede the pending record and a later call can retry.
#![allow(non_snake_case)]

use super::super::{SAMException, SAMFormatException, SAMLineError, SAMRecord, SAMRecordError};
use super::{CloseableIterator, IteratorError};
use std::{
    collections::VecDeque,
    fmt, io,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
};

#[derive(Debug)]
pub enum SAMRecordPrefetchError {
    Closed,
    Empty,
    Source {
        class: &'static str,
        message: String,
    },
    Io(io::Error),
    Worker(String),
}
impl SAMRecordPrefetchError {
    pub fn source(class: &'static str, message: impl Into<String>) -> Self {
        Self::Source {
            class,
            message: message.into(),
        }
    }
    pub fn className(&self) -> &'static str {
        match self {
            Self::Closed => "java.lang.IllegalStateException",
            Self::Empty => "java.util.NoSuchElementException",
            Self::Source { class, .. } => class,
            Self::Io(_) => "htsjdk.samtools.util.RuntimeIOException",
            Self::Worker(_) => "java.lang.RuntimeException",
        }
    }
    pub fn getMessage(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for SAMRecordPrefetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("iterator has been closed"),
            Self::Empty => f.write_str("SAMRecordPrefetchingIterator is empty"),
            Self::Source { message, .. } | Self::Worker(message) => f.write_str(message),
            Self::Io(e) => fmt::Display::fmt(e, f),
        }
    }
}
impl std::error::Error for SAMRecordPrefetchError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}
impl From<io::Error> for SAMRecordPrefetchError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<SAMRecordError> for SAMRecordPrefetchError {
    fn from(e: SAMRecordError) -> Self {
        Self::source(e.className(), e.getMessage())
    }
}
impl From<SAMLineError> for SAMRecordPrefetchError {
    fn from(e: SAMLineError) -> Self {
        Self::source(e.className(), e.getMessage())
    }
}
impl From<SAMFormatException> for SAMRecordPrefetchError {
    fn from(e: SAMFormatException) -> Self {
        Self::source(e.getClassName(), e.to_string())
    }
}
impl From<SAMException> for SAMRecordPrefetchError {
    fn from(e: SAMException) -> Self {
        Self::source(e.getClassName(), e.to_string())
    }
}
use SAMRecordPrefetchError as Error;
type Outcome<T> = Result<T, Error>;
type Cleanup = Box<dyn FnOnce() + Send>;
type ReadNext<I> = fn(&mut I) -> Outcome<Option<SAMRecord>>;

struct State {
    records: VecDeque<Outcome<SAMRecord>>,
    pending: bool,
    stop: bool,
    allowed: i32,
    failed_reservations: i32,
    error_waiting: bool,
}
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    limit: i32,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(state).unwrap_or_else(|e| e.into_inner())
    }
    fn reserve(&self, bases: i32) -> bool {
        let mut state = self.lock();
        loop {
            if state.stop {
                return false;
            }
            // A single oversized record is admitted when the full budget is
            // available. This also permits a limit smaller than one base.
            if !state.error_waiting {
                if state.allowed >= bases || state.allowed >= self.limit {
                    state.allowed = state.allowed.wrapping_sub(bases);
                    return true;
                }
                // HTSJDK charges the failed lookahead too. If only those
                // reservations remain and no record can return permits, free
                // them so a transient failure cannot deadlock the consumer.
                if state.records.is_empty() && state.failed_reservations != 0 {
                    state.allowed = state.allowed.wrapping_add(state.failed_reservations);
                    state.failed_reservations = 0;
                    continue;
                }
            }
            state = self.wait(state);
        }
    }
    fn prefetch<I>(&self, source: &mut I, mut current: SAMRecord, next: ReadNext<I>) {
        loop {
            let bases = current.getReadLength();
            if !self.reserve(bases) {
                return;
            }
            // Keep the source outside the queue lock. Consumers can drain
            // completed work while the next read blocks.
            match next(source) {
                Ok(next_record) => {
                    let mut state = self.lock();
                    state.pending = next_record.is_some();
                    state.records.push_back(Ok(current));
                    self.changed.notify_all();
                    match next_record {
                        Some(record) => current = record,
                        None => return,
                    }
                }
                Err(e) => {
                    let mut state = self.lock();
                    state.failed_reservations = state.failed_reservations.wrapping_add(bases);
                    state.records.push_back(Err(e));
                    // Allow at most one outstanding failure. A permanently
                    // failing source must not grow the queue without bound.
                    state.error_waiting = true;
                    self.changed.notify_all();
                }
            }
        }
    }
}

pub struct SAMRecordPrefetchingIterator {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<Cleanup>>,
}
impl SAMRecordPrefetchingIterator {
    pub fn new(
        source: impl Iterator<Item = SAMRecord> + Send + 'static,
        basePrefetchLimit: i32,
    ) -> Outcome<Self> {
        Self::spawn(source, basePrefetchLimit, |i| Ok(i.next()), |_| {})
    }
    pub fn fromCloseable(
        source: impl CloseableIterator<Item = SAMRecord> + Send + 'static,
        basePrefetchLimit: i32,
    ) -> Outcome<Self> {
        Self::spawn(
            source,
            basePrefetchLimit,
            |i| Ok(if i.hasNext() { i.next() } else { None }),
            |i| i.close(),
        )
    }
    pub fn fromFallible<E: Into<Error>>(
        source: impl Iterator<Item = Result<SAMRecord, E>> + Send + 'static,
        basePrefetchLimit: i32,
    ) -> Outcome<Self> {
        Self::spawn(
            source,
            basePrefetchLimit,
            |i| i.next().transpose().map_err(Into::into),
            |_| {},
        )
    }
    pub fn fromFallibleCloseable<E: Into<Error>>(
        source: impl CloseableIterator<Item = Result<SAMRecord, E>> + Send + 'static,
        basePrefetchLimit: i32,
    ) -> Outcome<Self> {
        Self::spawn(
            source,
            basePrefetchLimit,
            |i| {
                if i.hasNext() {
                    i.next().transpose().map_err(Into::into)
                } else {
                    Ok(None)
                }
            },
            |i| i.close(),
        )
    }
    fn spawn<I: Send + 'static>(
        mut source: I,
        limit: i32,
        next: ReadNext<I>,
        close: fn(&mut I),
    ) -> Outcome<Self> {
        let first = next(&mut source)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                records: VecDeque::new(),
                pending: first.is_some(),
                stop: false,
                allowed: limit,
                failed_reservations: 0,
                error_waiting: false,
            }),
            changed: Condvar::new(),
            limit,
        });
        let producer = shared.clone();
        let worker = thread::Builder::new()
            .name("SAMRecordPrefetchingIteratorThread".into())
            .spawn(move || -> Cleanup {
                if let Some(current) = first {
                    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| {
                        producer.prefetch(&mut source, current, next)
                    })) {
                        let message = payload
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                            .unwrap_or("SAM prefetch worker panicked");
                        let mut state = producer.lock();
                        state.pending = false;
                        state
                            .records
                            .push_back(Err(Error::Worker(message.to_owned())));
                        producer.changed.notify_all();
                    }
                }
                Box::new(move || close(&mut source))
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }
    pub fn hasNext(&self) -> Outcome<bool> {
        if self.worker.is_none() {
            return Err(Error::Closed);
        }
        let state = self.shared.lock();
        Ok(state.pending || !state.records.is_empty())
    }
    /// Despite the Java method name, the count is in bases, including a
    /// reservation acquired while advancing the source.
    pub fn readsInQueue(&self) -> i32 {
        self.shared.limit.wrapping_sub(self.shared.lock().allowed)
    }
    pub fn nextOrError(&mut self) -> Outcome<SAMRecord> {
        if self.worker.is_none() {
            return Err(Error::Closed);
        }
        let mut state = self.shared.lock();
        loop {
            if let Some(result) = state.records.pop_front() {
                match &result {
                    Ok(record) => {
                        state.allowed = state.allowed.wrapping_add(record.getReadLength())
                    }
                    Err(_) => state.error_waiting = false,
                }
                self.shared.changed.notify_all();
                return result;
            }
            if !state.pending {
                return Err(Error::Empty);
            }
            state = self.shared.wait(state);
        }
    }
    pub fn remove(&mut self) -> Result<(), IteratorError> {
        CloseableIterator::remove(self)
    }

    /// Signal the producer, join it and run the source's close hook on this
    /// thread exactly once. A blocking read must return before join completes.
    pub fn close(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.shared.lock().stop = true;
            self.shared.changed.notify_all();
            if let Ok(cleanup) = worker.join() {
                cleanup();
            }
        }
    }
}
impl Iterator for SAMRecordPrefetchingIterator {
    type Item = Outcome<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        if SAMRecordPrefetchingIterator::hasNext(self).unwrap_or(false) {
            Some(self.nextOrError())
        } else {
            None
        }
    }
}
impl CloseableIterator for SAMRecordPrefetchingIterator {
    fn hasNext(&mut self) -> bool {
        SAMRecordPrefetchingIterator::hasNext(self).unwrap_or(false)
    }
    fn close(&mut self) {
        SAMRecordPrefetchingIterator::close(self);
    }
}
impl Drop for SAMRecordPrefetchingIterator {
    fn drop(&mut self) {
        self.close();
    }
}
