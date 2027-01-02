//! HTSJDK 5.0.0 bounded asynchronous writing with a shared worker pool.
//!
//! Each writer has a FIFO queue and at most one active drain. Distinct
//! writers may execute concurrently. Use one producer per writer and call
//! close explicitly to observe pending errors. Dropping the pool also
//! finishes pending work, but cannot return errors to the caller.
#![allow(non_snake_case)]
use super::{Writer, WriterError};
use std::{
    collections::VecDeque,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

type Result<T> = std::result::Result<T, WriterError>;
type Task = Box<dyn FnOnce() + Send>;
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
fn invalid(message: impl Into<String>) -> WriterError {
    WriterError::new("java.lang.IllegalArgumentException", message)
}
fn closed() -> WriterError {
    WriterError::new(
        "htsjdk.samtools.util.RuntimeIOException",
        "Attempt to add record to closed writer.",
    )
}
fn async_failure(error: WriterError, on_worker: bool) -> WriterError {
    let error = if on_worker {
        error
    } else {
        error.into_relayed_failure()
    };
    WriterError::withCause(
        "java.lang.RuntimeException",
        "Exception while writing records asynchronously",
        error,
    )
}
fn close_failure(error: WriterError) -> WriterError {
    let cause = WriterError::withCause(
        "java.lang.RuntimeException",
        "Caught exception while closing PooledWriter.",
        error,
    );
    WriterError::withCause(
        "java.util.concurrent.CompletionException",
        cause.qualifiedMessage(),
        cause,
    )
}
fn invoke(f: impl FnOnce() -> Result<()>) -> Result<()> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|failure| {
        let message = failure
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| failure.downcast_ref::<&str>().copied())
            .unwrap_or("Writer callback panicked");
        Err(WriterError::new("java.lang.RuntimeException", message))
    })
}

/// The queue is transferred to the pool. A queue may be preloaded before
/// registration. Validation compares the threshold to its remaining space.
pub struct WriterQueue<A> {
    items: VecDeque<A>,
    capacity: i32,
}
impl<A> WriterQueue<A> {
    pub fn bounded(capacity: i32) -> Result<Self> {
        if capacity <= 0 {
            return Err(WriterError::withoutMessage(
                "java.lang.IllegalArgumentException",
            ));
        }
        Ok(Self {
            items: VecDeque::new(),
            capacity,
        })
    }
    pub fn unbounded() -> Self {
        Self {
            items: VecDeque::new(),
            capacity: i32::MAX,
        }
    }
    pub fn size(&self) -> i32 {
        self.items.len() as i32
    }
    pub(crate) fn remainingCapacity(&self) -> i32 {
        self.capacity - self.size()
    }
    pub fn offer(&mut self, item: A) -> bool {
        if self.remainingCapacity() == 0 {
            return false;
        }
        self.items.push_back(item);
        true
    }
}
impl<A> Default for WriterQueue<A> {
    fn default() -> Self {
        Self::unbounded()
    }
}

#[derive(Default)]
struct Work {
    tasks: VecDeque<Task>,
    idle: usize,
    stopped: bool,
}
#[derive(Default)]
struct Dispatch {
    work: Mutex<Work>,
    available: Condvar,
}
impl Dispatch {
    fn run(&self) {
        loop {
            let task = {
                let mut work = lock(&self.work);
                while work.tasks.is_empty() && !work.stopped {
                    work.idle += 1;
                    work = self.available.wait(work).unwrap_or_else(|e| e.into_inner());
                    work.idle -= 1;
                }
                work.tasks.pop_front()
            };
            let Some(task) = task else { return };
            task();
        }
    }
}
struct Executor {
    dispatch: Arc<Dispatch>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    limit: usize,
}
impl Executor {
    fn new(limit: usize) -> Self {
        Self {
            dispatch: Arc::default(),
            threads: Mutex::new(Vec::new()),
            limit,
        }
    }
    fn submit(&self, task: Task) -> Result<()> {
        let mut work = lock(&self.dispatch.work);
        if work.stopped {
            return Err(WriterError::withoutMessage(
                "java.util.concurrent.RejectedExecutionException",
            ));
        }
        if work.tasks.len() >= work.idle {
            let mut threads = lock(&self.threads);
            if threads.len() < self.limit {
                let dispatch = self.dispatch.clone();
                let builder =
                    thread::Builder::new().name(format!("AsyncWriterPool-{}", threads.len()));
                match builder.spawn(move || dispatch.run()) {
                    Ok(worker) => threads.push(worker),
                    Err(e) if threads.is_empty() => return Err(e.into()),
                    Err(_) => {}
                }
            }
        }
        work.tasks.push_back(task);
        self.dispatch.available.notify_one();
        Ok(())
    }
    fn stop(&self) {
        lock(&self.dispatch.work).stopped = true;
        self.dispatch.available.notify_all();
    }
    fn shutdown(&self) {
        self.stop();
        let threads = std::mem::take(&mut *lock(&self.threads));
        for worker in threads {
            if worker.thread().id() != thread::current().id() {
                let _ = worker.join();
            }
        }
    }
}
impl Drop for Executor {
    fn drop(&mut self) {
        // A writer registered after a failed pool close can still have a
        // callback waiting on the caller. Let the workers drain queued tasks
        // and exit without joining from that caller's destructor. Explicit
        // successful pool close already joined the workers.
        self.stop();
    }
}

struct State<A> {
    queue: WriterQueue<A>,
    running: bool,
    closed: bool,
    close_on_worker: bool,
    failure: Option<WriterError>,
    completion: Option<Result<()>>,
}
struct Entry<A> {
    state: Mutex<State<A>>,
    sink: Mutex<Box<dyn Writer<A> + Send>>,
    changed: Condvar,
    threshold: i32,
}

// The pool can retain writers for several item types at once.
trait Finalizer: Send + Sync {
    fn begin(self: Arc<Self>, executor: &Executor, on_worker: bool) -> bool;
    fn wait(&self) -> Result<()>;
}
impl<A: Send + 'static> Entry<A> {
    fn schedule(self: &Arc<Self>, state: &mut State<A>, executor: &Executor) -> Result<()> {
        debug_assert!(!state.running);
        let entry = self.clone();
        executor.submit(Box::new(move || entry.drain()))?;
        state.running = true;
        Ok(())
    }
    fn drain(&self) {
        let mut sink = lock(&self.sink);
        loop {
            let mut state = lock(&self.state);
            if let Some(item) = state.queue.items.pop_front() {
                self.changed.notify_all();
                drop(state);
                if let Err(e) = invoke(|| sink.write(item)) {
                    let mut state = lock(&self.state);
                    state.running = false;
                    if state.closed {
                        state.completion = Some(Err(async_failure(e, state.close_on_worker)));
                    } else {
                        // The next write, an explicit writer close, or a pool
                        // worker can observe this failure. Defer wrapping it
                        // until we know where it will be consumed.
                        state.failure = Some(e);
                    }
                    // Wake a producer stalled on capacity even when a
                    // failed sink leaves the remaining queue full.
                    self.changed.notify_all();
                    return;
                }
                continue;
            }
            if state.closed {
                let close_on_worker = state.close_on_worker;
                drop(state);
                let result = if close_on_worker {
                    invoke(|| sink.close())
                } else {
                    Ok(())
                };
                state = lock(&self.state);
                state.completion = Some(result);
            }
            state.running = false;
            self.changed.notify_all();
            return;
        }
    }
    fn write(self: &Arc<Self>, item: A, executor: &Executor, timeout: &AtomicI32) -> Result<()> {
        let mut state = lock(&self.state);
        loop {
            if state.closed {
                return Err(closed());
            }
            if let Some(error) = state.failure.take() {
                state.closed = true;
                return Err(async_failure(error, false));
            }
            if state.queue.remainingCapacity() > 0 {
                break;
            }
            let seconds = timeout.load(Ordering::Relaxed);
            state = if seconds > 0 {
                self.changed
                    .wait_timeout(state, Duration::from_secs(seconds as u64))
                    .unwrap_or_else(|e| e.into_inner())
                    .0
            } else {
                self.changed.wait(state).unwrap_or_else(|e| e.into_inner())
            };
        }
        state.queue.items.push_back(item);
        if !state.running && state.queue.size() >= self.threshold {
            self.schedule(&mut state, executor)?;
        }
        Ok(())
    }
}
impl<A: Send + 'static> Finalizer for Entry<A> {
    // A closing writer needs a drain even when it never hit its threshold.
    // Let an existing drain close itself to avoid occupying a worker waiting
    // for a second task on the same executor.
    fn begin(self: Arc<Self>, executor: &Executor, on_worker: bool) -> bool {
        let mut state = lock(&self.state);
        if state.closed {
            return false;
        }
        state.closed = true;
        state.close_on_worker = on_worker;
        if let Some(error) = state.failure.take() {
            state.completion = Some(Err(async_failure(error, on_worker)));
        } else if !state.running {
            if let Err(e) = self.schedule(&mut state, executor) {
                state.completion = Some(Err(e));
            }
        }
        self.changed.notify_all();
        true
    }
    fn wait(&self) -> Result<()> {
        let mut state = lock(&self.state);
        loop {
            if let Some(outcome) = &state.completion {
                return outcome.clone();
            }
            state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// A single producer handle. Dropping the handle leaves queued items under
/// the pool's ownership, matching a writer retained only by the pool.
pub struct PooledWriter<A> {
    entry: Arc<Entry<A>>,
    executor: Arc<Executor>,
    timeout: Arc<AtomicI32>,
}
impl<A: Send + 'static> Writer<A> for PooledWriter<A> {
    fn write(&mut self, item: A) -> Result<()> {
        self.entry.write(item, &self.executor, &self.timeout)
    }
    fn close(&mut self) -> Result<()> {
        if self.entry.clone().begin(&self.executor, false) {
            self.entry.wait()?;
            invoke(|| lock(&self.entry.sink).close())?;
        }
        Ok(())
    }
}

pub struct AsyncWriterPool {
    executor: Arc<Executor>,
    timeout: Arc<AtomicI32>,
    writers: Vec<Arc<dyn Finalizer>>,
    closed: bool,
}
impl Default for AsyncWriterPool {
    fn default() -> Self {
        Self::new()
    }
}
impl AsyncWriterPool {
    pub fn new() -> Self {
        let count = thread::available_parallelism().map_or(1, usize::from);
        Self::configured(count)
    }
    pub fn withThreads(threads: i32) -> Result<Self> {
        if threads < 1 {
            return Err(invalid(format!("Threads must be >= 1: {threads}")));
        }
        if threads > 32767 {
            return Err(WriterError::withoutMessage(
                "java.lang.IllegalArgumentException",
            ));
        }
        Ok(Self::configured(threads as usize))
    }
    fn configured(count: usize) -> Self {
        Self {
            executor: Arc::new(Executor::new(count)),
            timeout: Arc::new(AtomicI32::new(5)),
            writers: Vec::new(),
            closed: false,
        }
    }
    pub fn getTimeoutSeconds(&self) -> i32 {
        self.timeout.load(Ordering::Relaxed)
    }
    pub fn setTimeoutSeconds(&mut self, seconds: i32) {
        self.timeout.store(seconds, Ordering::Relaxed)
    }
    pub fn pool<A: Send + 'static>(
        &mut self,
        writer: impl Writer<A> + Send + 'static,
        queue: WriterQueue<A>,
        writeThreshold: i32,
    ) -> Result<PooledWriter<A>> {
        if writeThreshold <= 0 {
            return Err(invalid(format!(
                "writeThreshold must be >= 1: {writeThreshold}"
            )));
        }
        let remaining = queue.remainingCapacity();
        if writeThreshold > remaining {
            return Err(invalid(format!("writeThreshold ({writeThreshold}) can't be larger then queue capacity ({remaining}).")));
        }
        let entry = Arc::new(Entry {
            state: Mutex::new(State {
                queue,
                running: false,
                closed: false,
                close_on_worker: false,
                failure: None,
                completion: None,
            }),
            sink: Mutex::new(Box::new(writer)),
            changed: Condvar::new(),
            threshold: writeThreshold,
        });
        self.writers.push(entry.clone());
        Ok(PooledWriter {
            entry,
            executor: self.executor.clone(),
            timeout: self.timeout.clone(),
        })
    }
    /// Schedule every pending close before waiting. If several writers fail,
    /// report the first in registration order, after all have finished.
    pub fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let pending: Vec<_> = self
            .writers
            .iter()
            .filter(|entry| Arc::clone(entry).begin(&self.executor, true))
            .collect();
        let mut failure = None;
        for entry in pending {
            if let Err(error) = entry.wait() {
                failure.get_or_insert(error);
            }
        }
        // In Java a failed allOf(...).join() exits before shutdown. The
        // pool is still marked closed, but a new writer can submit work.
        if let Some(error) = failure {
            return Err(close_failure(error));
        }
        self.executor.shutdown();
        Ok(())
    }
}
impl Drop for AsyncWriterPool {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
