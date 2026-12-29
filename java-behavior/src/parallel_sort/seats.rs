// Clean-room unit 05, second writing: java.util.Arrays.parallelSort of objects.
// Written from public documents and from black-box observation of the reference JVM (Temurin 17, Linux x86-64), without
// OpenJDK source. The rules that the comments cite (MODEL.md) are in docs/parallel_sort.md. The probes, their raw output and the
// acceptance report are kept outside of this repository, in the evidence archive of the project under unit 05.

//! Shares a fixed number of threads among tasks that divide again and again.

use std::convert::Infallible;
use std::panic::resume_unwind;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;

/// How many more threads may start. Every running thread has a seat. The counter guards no other
/// data, so relaxed ordering is enough.
pub(super) struct Seats {
    threads: usize,
    free: AtomicUsize,
}

impl Seats {
    /// Seats for this many threads, one of them taken by the caller.
    pub(super) fn new(threads: usize) -> Self {
        let threads = threads.max(1);
        Seats {
            threads,
            free: AtomicUsize::new(threads - 1),
        }
    }

    /// With how many threads these seats were made.
    pub(super) fn threads(&self) -> usize {
        self.threads
    }

    /// Takes a free seat, if there is one.
    fn take(&self) -> bool {
        let mut free = self.free.load(Ordering::Relaxed);
        while free > 0 {
            match self.free.compare_exchange_weak(
                free,
                free - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(now) => free = now,
            }
        }
        false
    }

    /// Runs two independent tasks, at the same time if a seat is free. If both fail, the failure
    /// of the first is returned, as if they had run one after the other.
    pub(super) fn both<A, B: Send, E: Send>(
        &self,
        first: impl FnOnce() -> Result<A, E>,
        second: impl FnOnce() -> Result<B, E> + Send,
    ) -> Result<(A, B), E> {
        if !self.take() {
            return Ok((first()?, second()?));
        }
        // The task that ends first gives its seat back; the other thread goes on with its own.
        let one_has_ended = AtomicBool::new(false);
        let leave = || {
            if !one_has_ended.swap(true, Ordering::Relaxed) {
                self.free.fetch_add(1, Ordering::Relaxed);
            }
        };
        // Both threads can get at the second task: if no thread can be started, this one does it.
        let second = Mutex::new(Some(second));
        let run_second = || {
            let task = second.lock().ok().and_then(|mut task| task.take());
            task.map(|task| task())
        };
        thread::scope(|scope| {
            let other = thread::Builder::new().spawn_scoped(scope, || {
                let result = run_second();
                leave();
                result
            });
            let first_result = first();
            leave();
            let second_result = match other {
                Ok(other) => other.join().unwrap_or_else(|panic| resume_unwind(panic)),
                Err(_) => None,
            };
            let first_result = first_result?;
            match second_result.or_else(run_second) {
                Some(second_result) => Ok((first_result, second_result?)),
                None => unreachable!("the second task runs once"),
            }
        })
    }

    /// The same for tasks that cannot fail.
    pub(super) fn both_succeed<A, B: Send>(
        &self,
        first: impl FnOnce() -> A,
        second: impl FnOnce() -> B + Send,
    ) -> (A, B) {
        let Ok(results) = self.both(|| Ok::<_, Infallible>(first()), || Ok(second()));
        results
    }
}
