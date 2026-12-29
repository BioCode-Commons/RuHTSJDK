/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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
//! The number of threads that this library may use, decided in one place, and the
//! threads themselves. There is no counterpart in HTSJDK.
//!
//! One pool serves the whole process. It has [`threads()`] - 1 threads, so that together
//! with the thread that waits for the results no more than [`threads()`] of them compute.
//! [`reserve`] lets fewer of them compute, for threads that a caller starts itself.
//! A thread starts when a job finds no idle one, and then stays for later jobs. Jobs
//! start in the order in which they were submitted, whatever stream they belong to. Those
//! of a stream from [`Ordered::for_long_work_ahead`] let all others start first.
//!
//! [`Ordered`] is the only way to use the pool. It returns the results of a stream in the
//! order of its jobs. While it waits, it runs jobs from the queue itself. Hence every job
//! is done even if no thread can be started, and a wait cannot end in a deadlock as long
//! as no job waits for another one. It also runs jobs instead of making a long queue longer.
//! While it waits for a short job, it leaves those of [`Ordered::for_long_jobs`] to others.

use std::{
    collections::VecDeque,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
    },
    thread::{self, Thread},
};

/// More threads rarely shorten a run, since the calling thread becomes the limit.
pub const DEFAULT_LIMIT: usize = 8;

static THREADS: OnceLock<usize> = OnceLock::new();

/// CPUs that the process may use, after CPU affinity and container quotas.
pub fn allowed() -> usize {
    thread::available_parallelism().map_or(1, usize::from)
}

// Equivalence: EQH-EQUAL-RECORDS
/// The number of processors that Java reports for this process. Some results of HTSJDK depend
/// on it, for example the order of equal records in a sort. It is not a number of threads.
///
/// It is the number of online CPUs in the affinity mask, or the CPU quota of the control
/// group, rounded up, if that is less. [`allowed`] rounds down and also follows the quotas of
/// the groups above. The rule was found with runs of Temurin 17, on hosts without offline
/// CPUs. It covers version 2 of control groups; a quota of version 1 is not seen.
pub fn java_processors() -> usize {
    static COUNT: OnceLock<usize> = OnceLock::new();
    *COUNT.get_or_init(|| {
        let field = |path, name| {
            let text = std::fs::read_to_string(path).ok()?;
            let value = text.lines().find_map(|line| line.strip_prefix(name))?;
            Some(value.trim().to_owned())
        };
        let mask = field("/proc/self/status", "Cpus_allowed_list:");
        // The mask can contain CPUs that the host could have.
        let online = field("/sys/devices/system/cpu/online", "").or_else(|| mask.clone());
        let cpus = mask.zip(online);
        let cpus = cpus.and_then(|(mask, online)| count_common_cpus(&mask, &online));
        let cpus = cpus.unwrap_or_else(allowed);
        let group = field("/proc/self/cgroup", "0::").unwrap_or_default();
        let quota = std::fs::read_to_string(format!("/sys/fs/cgroup{group}/cpu.max"))
            .or_else(|_| std::fs::read_to_string("/sys/fs/cgroup/cpu.max"));
        let quota = quota.ok().and_then(|text| quota_cpus(&text));
        quota.map_or(cpus, |quota| quota.min(cpus)).max(1)
    })
}

/// CPUs from the first number up to the second one, which is no longer part of them.
type Cpus = (usize, usize);

/// Read a list that looks like `0-3,8`.
fn cpu_list(text: &str) -> Option<Vec<Cpus>> {
    let range = |part: &str| {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        Some((first.parse().ok()?, last.parse::<usize>().ok()? + 1))
    };
    text.trim().split(',').map(range).collect()
}

/// The CPUs that are in both lists.
fn common_cpus(a: &[Cpus], b: &[Cpus]) -> Vec<Cpus> {
    let pairs = a.iter().flat_map(|x| b.iter().map(move |y| (x, y)));
    let common = pairs.map(|(x, y)| (x.0.max(y.0), x.1.min(y.1)));
    common.filter(|(first, end)| first < end).collect()
}

fn count_cpus(list: &[Cpus]) -> usize {
    list.iter().map(|(first, end)| end - first).sum()
}

/// Count the CPUs that are in both lists.
fn count_common_cpus(a: &str, b: &str) -> Option<usize> {
    Some(count_cpus(&common_cpus(&cpu_list(a)?, &cpu_list(b)?)))
}

// Equivalence: EQH-VCF-AHEAD
/// Whether all CPUs that the process may use share one L3 cache. This is decided once. Two
/// threads that pass many small objects to each other are slow if they use different caches,
/// and can then need more time than one thread. An answer that isn't clear counts as no.
pub(crate) fn one_cache() -> bool {
    static ONE: OnceLock<bool> = OnceLock::new();
    let read = |path: &str| std::fs::read_to_string(path).ok();
    // The unit tests compare the results of several threads on every machine.
    *ONE.get_or_init(|| cfg!(test) || cpus_share_a_cache(&read).unwrap_or(false))
}

// Equivalence: EQH-VCF-AHEAD
/// `read` returns the text of a file of `/proc` or `/sys`.
fn cpus_share_a_cache(read: &dyn Fn(&str) -> Option<String>) -> Option<bool> {
    let status = read("/proc/self/status")?;
    let name = "Cpus_allowed_list:";
    let mask = status.lines().find_map(|line| line.strip_prefix(name))?;
    // The mask can contain CPUs that the host could have, but a cache only lists online ones.
    let online = read("/sys/devices/system/cpu/online")?;
    let usable = common_cpus(&cpu_list(mask)?, &cpu_list(&online)?);
    let first = usable.first()?.0;
    // The number behind `index` is not the level.
    let shared = (0..8).find_map(|index| {
        let cache = format!("/sys/devices/system/cpu/cpu{first}/cache/index{index}");
        let level = read(&format!("{cache}/level"))?;
        (level.trim() == "3").then(|| read(&format!("{cache}/shared_cpu_list")))
    })??;
    let shared = common_cpus(&usable, &cpu_list(&shared)?);
    Some(count_cpus(&shared) == count_cpus(&usable))
}

/// The CPUs of a quota like `250000 100000`, rounded up. There is none if it begins with `max`.
fn quota_cpus(text: &str) -> Option<usize> {
    let (quota, period) = text.trim().split_once(' ')?;
    let period = period.parse().ok().filter(|&period| period > 0)?;
    Some(quota.parse::<usize>().ok()?.div_ceil(period))
}

/// Set the number of threads for this process, at most [`allowed`]. An application calls
/// this before it opens the first file. It returns false if the number is already in use.
pub fn request(threads: usize) -> bool {
    THREADS.set(threads.clamp(1, allowed())).is_ok()
}

/// All threads that compute, including the calling one. With 1, everything runs on the
/// calling thread.
pub fn threads() -> usize {
    *THREADS.get_or_init(|| allowed().min(DEFAULT_LIMIT))
}

thread_local! {
    static IN_JOB: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// Equivalence: EQH-CRAM-AHEAD, EQH-VCF-AHEAD
/// Includes jobs run by a caller helping the pool.
pub(crate) fn in_job() -> bool {
    IN_JOB.get()
}

type Job = Box<dyn FnOnce() + Send>;

/// What the jobs of a stream are to the threads that wait for something else.
#[derive(Clone, Copy, Default, PartialEq)]
enum Kind {
    #[default]
    Short,
    /// [`Ordered::for_long_jobs`]
    Long,
    /// [`Ordered::for_long_work_ahead`]
    Ahead,
}

struct Queued {
    job: Job,
    long: bool,
}

#[derive(Default)]
struct Pool {
    queue: VecDeque<Queued>,
    /// Long jobs ahead of their need. They start while `queue` is empty.
    ahead: VecDeque<Job>,
    /// The thread that became idle last is woken first. A light load then keeps a few
    /// threads busy instead of waking all of them in turn.
    idle: Vec<Thread>,
    started: usize,
    /// Threads outside the pool that compute, besides the calling one.
    reserved: usize,
}

impl Pool {
    /// Whether `more` threads of the pool, besides those that are not idle, may compute.
    fn may_run(&self, more: usize) -> bool {
        self.started - self.idle.len() + more + self.reserved < threads()
    }

    /// The next job for a thread that waits for a result of this kind. With `Ahead` it takes
    /// whatever comes, as the threads of the pool do.
    fn next(&mut self, waits_for: Kind) -> Option<Job> {
        let first = match waits_for {
            Kind::Short => self.queue.iter().position(|queued| !queued.long)?,
            Kind::Long | Kind::Ahead => 0,
        };
        match self.queue.remove(first) {
            None if waits_for == Kind::Ahead => self.ahead.pop_front(),
            queued => queued.map(|queued| queued.job),
        }
    }
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    queue: VecDeque::new(),
    ahead: VecDeque::new(),
    idle: Vec::new(),
    started: 0,
    reserved: 0,
});

/// Threads that a caller has taken from the budget of the pool. Dropping it gives them back.
#[must_use]
pub struct Reservation(usize);

// Equivalence: EQH-POOL
/// Count `threads` threads that the caller starts itself among the [`threads()`] of the
/// process. As long as the result lives, the pool lets that many threads fewer compute, down to
/// none; a job that has started runs to its end. The end of the reservation wakes no thread:
/// the jobs that wait are started with the next one that is submitted, or are run by the thread
/// that takes the results.
pub fn reserve(threads: usize) -> Reservation {
    lock(&POOL).reserved += threads;
    Reservation(threads)
}
impl Drop for Reservation {
    fn drop(&mut self) {
        lock(&POOL).reserved -= self.0;
    }
}

/// The value also after a panic of a thread that held it. Only for values that such a panic
/// cannot leave half changed. In this file the callback of `Ordered::visit` alone runs under a
/// lock, and it cannot change the result.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Jobs in the queue beyond which the thread that submits does a part of the work itself. One
/// stream stays below this. Together, many streams could fill the memory with their data.
fn queue_limit() -> usize {
    4 * threads()
}

// Equivalence: EQH-POOL
fn submit(job: Job, kind: Kind) {
    let is_full = |pool: &Pool| pool.queue.len() + pool.ahead.len() >= queue_limit();
    while kind != Kind::Ahead && is_full(&lock(&POOL)) {
        // If only long jobs are left, it has to be one of them.
        let _ = help(kind) || help(Kind::Ahead);
    }
    let mut pool = lock(&POOL);
    if kind != Kind::Ahead {
        let long = kind == Kind::Long;
        pool.queue.push_back(Queued { job, long });
    } else if !is_full(&pool) {
        pool.ahead.push_back(job);
    } else {
        // Its stream has the job. The thread that waits for the result will do it.
        return;
    }
    if !pool.may_run(1) {
        // A thread that is not idle or the one that waits for the result will do it.
        return;
    }
    if let Some(worker) = pool.idle.pop() {
        drop(pool);
        worker.unpark();
    } else {
        pool.started += 1;
        let name = format!("ruhtsjdk-{}", pool.started);
        drop(pool);
        if thread::Builder::new().name(name).spawn(work).is_err() {
            // The job stays in the queue for another thread or for the one that waits.
            lock(&POOL).started -= 1;
        }
    }
}

fn work() {
    let this = thread::current();
    loop {
        let mut pool = lock(&POOL);
        if pool.may_run(0) {
            if let Some(job) = pool.next(Kind::Ahead) {
                drop(pool);
                job();
                continue;
            }
        }
        pool.idle.push(this.clone());
        // `submit` takes this thread off the list before it wakes it.
        while pool.idle.iter().any(|idle| idle.id() == this.id()) {
            drop(pool);
            thread::park();
            pool = lock(&POOL);
        }
    }
}

// Equivalence: EQH-POOL
/// Run a job on this thread, which waits for a result of this kind. Return false if there was
/// nothing for it to run.
fn help(waits_for: Kind) -> bool {
    let job = lock(&POOL).next(waits_for);
    job.map(|job| job()).is_some()
}

struct Slot<T> {
    result: Mutex<Option<thread::Result<T>>>,
    /// Whether there is a result, for those who must not wait for its lock.
    ready: AtomicBool,
    done: Condvar,
    kind: Kind,
    /// The job of a stream for long work ahead, until a thread takes it. The queue of the pool
    /// only refers to it.
    ahead: Option<Mutex<Option<Job>>>,
}

impl<T> Slot<T> {
    // Equivalence: EQH-POOL
    /// Long work that nobody has begun is done here, whatever else waits. So the wait has an
    /// end even if other jobs never stop coming.
    fn wait(&self) -> MutexGuard<'_, Option<thread::Result<T>>> {
        loop {
            let result = lock(&self.result);
            if result.is_some() {
                return result;
            }
            drop(result);
            if self.run_ahead() {
                continue;
            }
            if !help(self.kind) {
                // `help` would have found the job in the queue, so a thread is running it.
                return self
                    .done
                    .wait_while(lock(&self.result), |result| result.is_none())
                    .unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

impl<T> Slot<T> {
    // Equivalence: EQH-POOL
    /// Run the job of a stream for long work, unless a thread has taken it.
    fn run_ahead(&self) -> bool {
        let job = self.ahead.as_ref().and_then(|job| lock(job).take());
        job.map(|job| job()).is_some()
    }
}

// Equivalence: EQH-POOL
/// The results of jobs on the pool, in the order in which the jobs were submitted.
///
/// A job must own its data and must not wait for another job. It runs on any thread, also on
/// one that waits for a result of another stream, so it must not use locks or thread-local
/// state that such a thread can hold. If a job panics, the panic
/// continues on the thread that asks for its result. Dropping this value drops all results.
/// Jobs that have not started by then are never run.
pub struct Ordered<T> {
    kind: Kind,
    slots: VecDeque<Arc<Slot<T>>>,
}

impl<T> Default for Ordered<T> {
    fn default() -> Self {
        Self {
            kind: Kind::Short,
            slots: VecDeque::new(),
        }
    }
}

impl<T: Send + 'static> Ordered<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// A stream for a few long jobs (tenths of a second) far ahead of the need for their
    /// results, such as the digest of a chromosome for a later slice. They start only while
    /// no job of another kind waits, and a thread that waits for a short job runs none of them.
    ///
    /// Not for work that others wait for, such as blocks to read or to write, nor for short
    /// jobs or many of them. While the pool has enough to do, nothing of it is done before
    /// [`take`](Self::take), and then the thread that asks does it alone.
    pub(crate) fn for_long_work_ahead() -> Self {
        Self {
            kind: Kind::Ahead,
            ..Self::default()
        }
    }

    /// A stream whose jobs take much longer than a block of a file, such as the containers of a
    /// CRAM file (a tenth of a second and more). A thread that waits for a short job leaves them
    /// alone: it is often the one that makes the work for all others, and they would run out of
    /// it. In all else this is like [`new`](Self::new).
    ///
    /// Not for jobs of a few milliseconds, since then the waiting thread is idle for nothing.
    pub(crate) fn for_long_jobs() -> Self {
        Self {
            kind: Kind::Long,
            ..Self::default()
        }
    }

    /// Jobs whose results have not been taken.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Whether a producer should take a result before it submits another job. The limit
    /// keeps every thread supplied and bounds the memory of the stream.
    pub fn is_full(&self) -> bool {
        self.len() >= 2 * threads()
    }

    pub fn submit(&mut self, job: impl FnOnce() -> T + Send + 'static) {
        let slot = Arc::new(Slot {
            result: Mutex::new(None),
            ready: AtomicBool::new(false),
            done: Condvar::new(),
            kind: self.kind,
            ahead: (self.kind == Kind::Ahead).then(Mutex::default),
        });
        let target = Arc::downgrade(&slot);
        let mut job: Job = Box::new(move || {
            if let Some(slot) = target.upgrade() {
                let previous = IN_JOB.replace(true);
                let result = catch_unwind(AssertUnwindSafe(job));
                IN_JOB.set(previous);
                let mut place = lock(&slot.result);
                *place = Some(result);
                // Whoever sees the result sees this, too.
                slot.ready.store(true, Ordering::Release);
                drop(place);
                slot.done.notify_all();
            }
        });
        if let Some(waiting) = &slot.ahead {
            *lock(waiting) = Some(job);
            let target = Arc::downgrade(&slot);
            job = Box::new(move || {
                if let Some(slot) = target.upgrade() {
                    slot.run_ahead();
                }
            });
        }
        self.slots.push_back(slot);
        submit(job, self.kind);
    }

    /// Whether the next result can be taken without waiting. `visit` holds the lock of a result
    /// while it shows it, so this does not ask for the lock.
    pub fn is_ready(&self) -> bool {
        let next = self.slots.front();
        next.is_some_and(|slot| slot.ready.load(Ordering::Acquire))
    }

    /// Wait for the next result and take it. Return None if there are no more jobs.
    pub fn take(&mut self) -> Option<T> {
        let result = self.slots.pop_front()?.wait().take();
        Some(
            result
                .expect("wait returns a result")
                .unwrap_or_else(|panic| resume_unwind(panic)),
        )
    }

    /// Wait for every result and show it to `visit`, in order, without taking it.
    /// The result of a job that panicked is left out. The caller must not begin another visit
    /// of the same stream in `visit`. All other questions are allowed there.
    pub fn visit(&self, mut visit: impl FnMut(&T)) {
        for slot in &self.slots {
            if let Some(Ok(value)) = &*slot.wait() {
                visit(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::rounds;
    use std::{
        collections::HashMap,
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
            mpsc::channel,
        },
        time::{Duration, Instant},
    };

    #[test]
    fn results_keep_the_order_of_their_jobs() {
        // Neighbouring jobs take very different times.
        let job = |i: u64| (0..i * 7919 % 5000).fold(i, |a, b| a ^ b.rotate_left(7));
        let expected: Vec<_> = (0..1000).map(job).collect();
        let mut results = Ordered::new();
        for i in 0..1000 {
            results.submit(move || job(i));
        }
        let mut seen = Vec::new();
        results.visit(|result| seen.push(*result));
        assert_eq!(seen, expected);
        let taken: Vec<_> = std::iter::from_fn(|| results.take()).collect();
        assert_eq!(taken, expected);
        assert!(results.is_empty());
    }

    #[test]
    fn a_visitor_can_ask_the_stream() {
        let (sender, receiver) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut results = Ordered::new();
            assert!(!results.is_ready());
            for i in 0..5 {
                results.submit(move || i);
            }
            let mut seen = Vec::new();
            results.visit(|&i| seen.push((i, results.is_ready(), results.len())));
            while results.take().is_some() {}
            assert!(!results.is_ready());
            sender.send(seen).unwrap();
        });
        // A thread that waits for itself never answers.
        let seen = receiver.recv_timeout(std::time::Duration::from_secs(60));
        let expected: Vec<_> = (0..5).map(|i| (i, true, 5)).collect();
        assert_eq!(seen, Ok(expected));
    }

    #[test]
    fn reserved_threads_are_missing_in_the_pool() {
        let in_pool = || {
            let mut results = Ordered::new();
            for _ in 0..100 {
                results.submit(|| {
                    let thread = thread::current();
                    thread.name().is_some_and(|n| n.starts_with("ruhtsjdk-"))
                });
            }
            std::iter::from_fn(|| results.take()).filter(|&b| b).count()
        };
        let all = reserve(threads());
        assert_eq!(in_pool(), 0);
        let more = reserve(1);
        drop(all);
        drop(more);
        // The pool goes on. How many jobs it gets depends on the scheduler.
        in_pool();
    }

    #[test]
    fn long_work_starts_when_no_other_job_waits() {
        let mut pool = Pool::default();
        let (order, seen) = channel();
        for i in 0..6 {
            let order = order.clone();
            let job = Box::new(move || order.send(i).unwrap());
            if i % 2 == 0 {
                pool.ahead.push_back(job);
            } else {
                pool.queue.push_back(Queued { job, long: false });
            }
        }
        for waits_for in [Kind::Short, Kind::Ahead] {
            while let Some(job) = pool.next(waits_for) {
                job();
            }
        }
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), [1, 3, 5, 0, 2, 4]);
    }

    #[test]
    fn who_waits_for_a_short_job_leaves_long_ones() {
        let mut pool = Pool::default();
        let (order, seen) = channel();
        for i in 0..6 {
            let order = order.clone();
            let job = Box::new(move || order.send(i).unwrap());
            let long = i % 3 != 1;
            pool.queue.push_back(Queued { job, long });
        }
        for waits_for in [Kind::Short, Kind::Long] {
            while let Some(job) = pool.next(waits_for) {
                job();
            }
        }
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), [1, 4, 0, 2, 3, 5]);
    }

    #[test]
    fn a_short_job_finds_room_among_long_ones() {
        both(|| {
            for _ in 0..rounds(20) {
                let jobs = 2 * queue_limit() + 3;
                let (mut long, mut short) = (Ordered::for_long_jobs(), Ordered::new());
                for i in 0..jobs {
                    long.submit(move || i);
                    if i % 5 == 0 {
                        short.submit(move || i);
                    }
                }
                assert!((0..jobs).step_by(5).all(|i| short.take() == Some(i)));
                assert!((0..jobs).all(|i| long.take() == Some(i)));
            }
        });
    }

    #[test]
    fn who_waits_for_a_short_job_does_no_long_work() {
        let _all = reserve(threads());
        for i in 0..rounds(10) {
            let (mut long, mut short, mut other) = (
                [Ordered::for_long_work_ahead, Ordered::for_long_jobs][i % 2](),
                Ordered::new(),
                Ordered::new(),
            );
            // In front of a full queue this thread may have to run one of them earlier.
            let waits = Arc::new(AtomicBool::new(false));
            let here = thread::current().id();
            for _ in 0..3 {
                let waits = Arc::clone(&waits);
                long.submit(move || waits.load(SeqCst) && thread::current().id() == here);
            }
            let started = Arc::new(AtomicBool::new(false));
            let begin = Arc::clone(&started);
            short.submit(move || {
                begin.store(true, SeqCst);
                thread::sleep(Duration::from_millis(5));
            });
            // Another thread does the short job.
            thread::scope(|scope| {
                scope.spawn(|| {
                    other.submit(|| ());
                    other.take();
                });
                while !started.load(SeqCst) {
                    thread::yield_now();
                }
                waits.store(true, SeqCst);
                short.take();
                waits.store(false, SeqCst);
            });
            while long.is_ready() {
                assert_eq!(long.take(), Some(false));
            }
        }
    }

    /// Long work for the tests. Every job counts its run and owns a part of `data`.
    struct Work {
        runs: Arc<Vec<AtomicUsize>>,
        results: Ordered<usize>,
    }

    impl Work {
        fn new(jobs: usize, panics: Option<usize>) -> Self {
            let runs: Arc<Vec<_>> = Arc::new((0..jobs).map(|_| AtomicUsize::new(0)).collect());
            let mut results = Ordered::for_long_work_ahead();
            for i in 0..jobs {
                let runs = Arc::clone(&runs);
                results.submit(move || {
                    runs[i].fetch_add(1, SeqCst);
                    if Some(i) == panics {
                        resume_unwind(Box::new(i));
                    }
                    i
                });
            }
            Self { runs, results }
        }

        /// Nothing of a stream that has gone starts any more, and nobody keeps its data. What
        /// runs at this moment ends, although no thread can get a job from the queue now.
        fn ends(self) -> Vec<usize> {
            let pool = lock(&POOL);
            drop(self.results);
            let end = Instant::now() + Duration::from_secs(60);
            while Arc::strong_count(&self.runs) > 1 && Instant::now() < end {
                thread::yield_now();
            }
            drop(pool);
            assert_eq!(Arc::strong_count(&self.runs), 1);
            let runs = self.runs.iter();
            runs.map(|runs| runs.load(SeqCst)).collect()
        }
    }

    /// Without a thread of the pool, and with all of them
    fn both(test: impl Fn()) {
        let all = reserve(threads());
        test();
        drop(all);
        test();
    }

    #[test]
    fn who_waits_for_long_work_does_it() {
        both(|| {
            for _ in 0..rounds(20) {
                let jobs = queue_limit() + 3;
                let mut work = Work::new(jobs, None);
                assert!((0..jobs).all(|i| work.results.take() == Some(i)));
                assert!(work.results.take().is_none());
                assert_eq!(work.ends(), vec![1; jobs]);
            }
        });
    }

    #[test]
    fn long_work_counts_for_the_limit_of_the_queue() {
        let _all = reserve(threads());
        for _ in 0..rounds(20) {
            let jobs = 3 * queue_limit();
            let mut work = Work::new(jobs, None);
            assert!(lock(&POOL).ahead.len() <= queue_limit());
            assert!((0..jobs).all(|i| work.results.take() == Some(i)));
        }
    }

    #[test]
    fn a_job_can_wait_for_long_work_of_its_own() {
        fn sum(depth: usize) -> usize {
            let mut results = Ordered::for_long_work_ahead();
            for i in 0..3 {
                results.submit(move || if depth == 0 { i } else { sum(depth - 1) });
            }
            std::iter::from_fn(|| results.take()).sum()
        }
        both(|| {
            for _ in 0..rounds(10) {
                let mut results = Ordered::new();
                for _ in 0..2 * threads() {
                    results.submit(|| sum(2));
                }
                assert!(std::iter::from_fn(|| results.take()).all(|sum| sum == 27));
            }
        });
    }

    #[test]
    fn long_work_ends_with_its_stream() {
        both(|| {
            for round in 0..rounds(50) {
                let taken = round % 7;
                let mut work = Work::new(7, None);
                assert!((0..taken).all(|i| work.results.take() == Some(i)));
                let runs = work.ends();
                assert!(runs[..taken].iter().all(|&runs| runs == 1));
                assert!(runs[taken..].iter().all(|&runs| runs <= 1));
            }
        });
    }

    #[test]
    fn a_panic_in_long_work_comes_with_its_result() {
        both(|| {
            for round in 0..rounds(50) {
                let bad = round % 7;
                let mut work = Work::new(7, Some(bad));
                for i in 0..7 {
                    let result = catch_unwind(AssertUnwindSafe(|| work.results.take()));
                    match result {
                        Ok(result) => assert!(i != bad && result == Some(i)),
                        Err(panic) => assert_eq!(panic.downcast_ref(), Some(&bad)),
                    }
                }
                assert_eq!(work.ends(), [1; 7]);
            }
        });
    }

    #[test]
    fn long_work_is_done_while_other_jobs_never_stop() {
        both(|| {
            let stop = AtomicBool::new(false);
            thread::scope(|scope| {
                scope.spawn(|| {
                    // The queue stays full. Nobody asks for these results.
                    let mut others = Ordered::new();
                    while !stop.load(SeqCst) {
                        others.submit(|| thread::sleep(Duration::from_micros(20)));
                        if others.len() > 2 * queue_limit() {
                            others = Ordered::new();
                        }
                    }
                });
                for _ in 0..rounds(20) {
                    let mut work = Work::new(3, None);
                    thread::sleep(Duration::from_micros(200));
                    assert!((0..3).all(|i| work.results.take() == Some(i)));
                }
                stop.store(true, SeqCst);
            });
        });
    }

    #[test]
    fn processors_are_counted_like_in_java() {
        assert_eq!(count_common_cpus("0-3,8", "0-167"), Some(5));
        assert_eq!(count_common_cpus("7", "0-7"), Some(1));
        // CPUs that are possible but not online
        assert_eq!(count_common_cpus("0-127", "0-7"), Some(8));
        assert_eq!(count_common_cpus("2-5,9,12-15", "0-3,8-13"), Some(5));
        assert_eq!(count_common_cpus("", "0-7"), None);
        let quotas = [50, 100, 101, 150, 200, 250, 299, 300, 350];
        let cpus = quotas.map(|q| quota_cpus(&format!("{q}000 100000\n")).unwrap());
        assert_eq!(cpus, [1, 1, 2, 2, 2, 3, 3, 3, 4]);
        assert_eq!(quota_cpus("35000 10000"), Some(4));
        assert_eq!(quota_cpus("max 100000"), None);
        assert_eq!(quota_cpus("1 0"), None);
    }

    /// Files of `/proc` and `/sys` for a mask, the online CPUs, and the lists of CPUs that
    /// share an L3 cache.
    fn machine(mask: &str, online: &str, caches: &[&str]) -> HashMap<String, String> {
        let cpu = "/sys/devices/system/cpu";
        let status =
            format!("Name:\tx\nCpus_allowed:\tff\nCpus_allowed_list:\t{mask}\nSeccomp:\t0\n");
        let mut files = HashMap::from([
            ("/proc/self/status".to_owned(), status),
            (format!("{cpu}/online"), format!("{online}\n")),
        ]);
        for list in caches {
            for n in cpu_list(list).unwrap().iter().flat_map(|c| c.0..c.1) {
                let levels = [
                    ("1", n.to_string()),
                    ("1", n.to_string()),
                    ("2", n.to_string()),
                ];
                let levels = levels.into_iter().chain([("3", (*list).to_owned())]);
                for (index, (level, shared)) in levels.enumerate() {
                    let cache = format!("{cpu}/cpu{n}/cache/index{index}");
                    files.insert(format!("{cache}/level"), format!("{level}\n"));
                    files.insert(format!("{cache}/shared_cpu_list"), format!("{shared}\n"));
                }
            }
        }
        files
    }

    fn shared(files: &HashMap<String, String>) -> Option<bool> {
        cpus_share_a_cache(&|path| files.get(path).cloned())
    }

    #[test]
    fn one_l3_cache_has_to_serve_all_usable_cpus() {
        // Two hardware threads for each core, the second ones behind all cores
        let groups = ["0-6,14-20", "7-13,21-27"];
        for (mask, expected) in [
            ("0-27", false),
            ("0-6", true),
            ("0-3", true),
            ("0-6,14-20", true),
            ("2,16", true),
            ("9", true),
            ("7-13,21-27", true),
            ("0-7", false),
            ("6-7", false),
            ("0,21", false),
            ("3,8,15", false),
        ] {
            let files = machine(mask, "0-27", &groups);
            assert_eq!(shared(&files), Some(expected), "{mask}");
        }
        assert_eq!(shared(&machine("0-7", "0-7", &["0-7"])), Some(true));
        // The kernel of a container shows the CPUs of the host, and the mask those of its cpuset.
        let host = |mask| machine(mask, "0-15", &["0-7", "8-15"]);
        assert_eq!(shared(&host("8-11")), Some(true));
        assert_eq!(shared(&host("6-9")), Some(false));
    }

    #[test]
    fn offline_cpus_do_not_count() {
        // The mask contains CPUs that are possible, and the list of a cache only online ones.
        let files = machine("0-127", "0-3", &["0-3"]);
        assert_eq!(shared(&files), Some(true));
        let files = machine("0-15", "0,2-3,8-15", &["0,2-3", "8-15"]);
        assert_eq!(shared(&files), Some(false));
        let files = machine("0-7", "0,2-3,8-15", &["0,2-3", "8-15"]);
        assert_eq!(shared(&files), Some(true));
        let files = machine("4-5", "0-3", &["0-3"]);
        assert_eq!(shared(&files), None);
    }

    #[test]
    fn the_cache_is_unknown_without_a_file() {
        let all = machine("1-2", "0-3", &["0-3"]);
        assert_eq!(shared(&all), Some(true));
        let cache = "/sys/devices/system/cpu/cpu1/cache/index3";
        for path in [
            "/proc/self/status",
            "/sys/devices/system/cpu/online",
            &format!("{cache}/level"),
            &format!("{cache}/shared_cpu_list"),
        ] {
            let mut files = all.clone();
            files.remove(path).unwrap();
            assert_eq!(shared(&files), None, "{path}");
            for text in ["", "\n", "x", "0-", "3-x\n"] {
                files.insert(path.to_owned(), text.to_owned());
                assert_eq!(shared(&files), None, "{path} {text:?}");
            }
        }
        // No L3 cache, and one with another index
        let mut files = all.clone();
        files.insert(format!("{cache}/level"), "2\n".to_owned());
        assert_eq!(shared(&files), None);
        let other = cache.replace("index3", "index1");
        files.insert(format!("{other}/level"), "3\n".to_owned());
        files.insert(format!("{other}/shared_cpu_list"), "0-1\n".to_owned());
        assert_eq!(shared(&files), Some(false));
        assert_eq!(shared(&HashMap::new()), None);
    }

    #[test]
    fn a_panic_reaches_the_thread_that_takes_the_result() {
        let mut results = Ordered::new();
        results.submit(|| 1);
        results.submit(|| resume_unwind(Box::new("job")));
        results.submit(|| 3);
        assert_eq!(results.take(), Some(1));
        assert!(catch_unwind(AssertUnwindSafe(|| results.take())).is_err());
        assert_eq!(results.take(), Some(3));
        assert_eq!(results.take(), None);
    }
}
