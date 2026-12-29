//! No wait for the pool lasts forever, and who waits for a short job runs no long one: EQH-POOL.
//! Each number of threads has a process of its own, in which nobody else uses the pool.
use super::pool::use_streams;
use crate::htsjdk::samtools::util::parallelism::{request, reserve, threads, Ordered};
use crate::testing::rounds;
use std::{
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const CHILD: &str = "RUHTSJDK_TEST_WAITS";
/// The exit status of a child that has run its case. One that finds no such test ends with 0.
const DONE: i32 = 77;
const LIMIT: Duration = Duration::from_secs(60);

#[test]
fn every_wait_ends() {
    let cases: [(&str, fn()); 8] = [
        ("behind long jobs", behind_long_jobs),
        ("all threads busy", all_threads_busy),
        ("jobs that wait", jobs_that_wait),
        ("panics", panics),
        ("dropped streams", dropped_streams),
        ("full queue", full_queue),
        ("order", order),
        ("streams of all kinds", streams_of_all_kinds),
    ];
    if let Ok(child) = std::env::var(CHILD) {
        let (count, case) = child.split_once(' ').unwrap();
        assert!(request(count.parse().unwrap()));
        let case = cases.iter().find(|(name, _)| *name == case).unwrap();
        for _ in 0..rounds(3) {
            case.1();
        }
        std::process::exit(DONE);
    }
    let name = "every_wait_ends";
    let path = module_path!().split_once("::").unwrap().1;
    for (case, _) in cases {
        for count in [1, 2, 3, 8] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("{path}::{name}")])
                .env(CHILD, format!("{count} {case}"))
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            let end = Instant::now() + LIMIT * rounds(1) as u32;
            let status = loop {
                match child.try_wait().unwrap() {
                    None if Instant::now() < end => thread::sleep(Duration::from_millis(2)),
                    status => break status,
                }
            };
            if status.is_none() {
                child.kill().unwrap();
                child.wait().unwrap();
            }
            let ended = status.is_some_and(|status| status.code() == Some(DONE));
            assert!(ended, "{case}, {count} threads: {status:?}");
        }
    }
}

type Stream = fn() -> Ordered<usize>;
const KINDS: [Stream; 3] = [
    Ordered::new,
    Ordered::for_long_jobs,
    Ordered::for_long_work_ahead,
];
const LONG: [Stream; 2] = [Ordered::for_long_jobs, Ordered::for_long_work_ahead];

/// Long jobs that end when the gate is open. The thread that submits them has to run one of them
/// if the queue is full of them; there they end at once. It must not run any while it waits for
/// a short job.
#[derive(Default)]
struct Gate {
    open: AtomicBool,
    begun: AtomicUsize,
    ended: AtomicUsize,
    waits: AtomicBool,
    disturbed: AtomicBool,
}
impl Gate {
    fn submit(self: &Arc<Self>, stream: &mut Ordered<usize>, count: usize) {
        let owner = thread::current().id();
        for i in 0..count {
            let gate = Arc::clone(self);
            stream.submit(move || {
                if thread::current().id() == owner {
                    gate.disturbed.fetch_or(gate.waits.load(SeqCst), SeqCst);
                    return i;
                }
                gate.begun.fetch_add(1, SeqCst);
                while !gate.open.load(SeqCst) {
                    thread::yield_now();
                }
                gate.ended.fetch_add(1, SeqCst);
                i
            });
        }
    }
    /// Short jobs in front of the closed gate
    fn short_jobs_end(&self, count: usize) {
        let mut short = Ordered::new();
        for i in 0..count {
            short.submit(move || i);
        }
        self.waits.store(true, SeqCst);
        takes(&mut short, count);
        self.waits.store(false, SeqCst);
        assert!(!self.disturbed.load(SeqCst));
        assert_eq!(self.ended.load(SeqCst), 0);
    }
    /// Every other thread that may compute has a job.
    fn wait_for_all(&self) {
        while self.begun.load(SeqCst) < threads() - 1 {
            thread::yield_now();
        }
    }
}

/// Wait until a thread of the pool has thrown away what streams have left in the queues. If they
/// are full, a long job ahead is not queued: only its stream has it, and nobody would begin it.
fn leftovers_go() {
    while threads() > 1 {
        let mut stream = Ordered::for_long_work_ahead();
        stream.submit(|| ());
        for _ in 0..1000 {
            if stream.is_ready() {
                return;
            }
            thread::yield_now();
        }
    }
}

fn takes(stream: &mut Ordered<usize>, count: usize) {
    assert!((0..count).all(|i| stream.take() == Some(i)));
    assert_eq!(stream.take(), None);
}

/// No thread of the pool computes. The job is the last one in the queue, and all others are long.
fn behind_long_jobs() {
    let _all = reserve(threads());
    for kind in LONG {
        for count in 1..4 {
            let gate = Arc::new(Gate::default());
            let mut long = kind();
            gate.submit(&mut long, 3);
            gate.short_jobs_end(count);
            takes(&mut long, 3);
        }
    }
}

/// Every thread of the pool has a long job, and more of them wait in the queue.
fn all_threads_busy() {
    for kind in LONG {
        leftovers_go();
        let gate = Arc::new(Gate::default());
        let mut long = kind();
        gate.submit(&mut long, threads() + 1);
        gate.wait_for_all();
        gate.short_jobs_end(5);
        gate.open.store(true, SeqCst);
        takes(&mut long, threads() + 1);
    }
}

/// A job of each kind that waits for jobs of each kind, which wait for others.
fn nested(depth: usize, seed: usize) -> usize {
    let mut streams = [0, 1, 2].map(|i| KINDS[(seed + i) % 3]());
    for (i, stream) in streams.iter_mut().enumerate() {
        for j in 0..2 {
            stream.submit(move || match depth {
                0 => 1,
                _ => nested(depth - 1, seed + i + j),
            });
        }
    }
    let mut sum = 0;
    // The last stream comes first now and then.
    for i in [seed % 3, (seed + 1) % 3, (seed + 2) % 3] {
        sum += std::iter::from_fn(|| streams[i].take()).sum::<usize>();
    }
    sum
}

fn jobs_that_wait() {
    let test = || {
        thread::scope(|scope| {
            for user in 0..3 {
                scope.spawn(move || {
                    for seed in user..user + 6 {
                        assert_eq!(nested(2, seed), 216);
                    }
                });
            }
        });
    };
    test();
    let _all = reserve(threads());
    test();
}

fn panics() {
    let test = || {
        for kind in KINDS {
            for bad in 0..4 {
                let (mut stream, mut other) = (kind(), Ordered::new());
                for i in 0..4 {
                    stream.submit(move || match i {
                        _ if i == bad => resume_unwind(Box::new(i)),
                        i => i,
                    });
                    other.submit(move || i);
                }
                takes(&mut other, 4);
                for i in 0..4 {
                    match catch_unwind(AssertUnwindSafe(|| stream.take())) {
                        Ok(result) => assert!(i != bad && result == Some(i)),
                        Err(panic) => assert_eq!(panic.downcast_ref(), Some(&bad)),
                    }
                }
            }
        }
    };
    test();
    let _all = reserve(threads());
    test();
}

/// The jobs of a stream that has gone are still in the queue, or run.
fn dropped_streams() {
    for kind in KINDS {
        leftovers_go();
        let gate = Arc::new(Gate::default());
        let mut gone = kind();
        gate.submit(&mut gone, threads() + 1);
        gate.wait_for_all();
        drop(gone);
        for next in KINDS {
            let mut stream = next();
            for i in 0..5 {
                stream.submit(move || i);
            }
            takes(&mut stream, 5);
        }
        assert_eq!(gate.begun.load(SeqCst), threads() - 1);
        gate.open.store(true, SeqCst);
        while gate.ended.load(SeqCst) < threads() - 1 {
            thread::yield_now();
        }
    }
}

/// Many more jobs than the queue takes, nearly all of them long
fn full_queue() {
    let test = || {
        let count = 10 * threads() + 3;
        let (mut long, mut short) = (Ordered::for_long_jobs(), Ordered::new());
        for i in 0..count {
            long.submit(move || i);
            if i % 20 == 19 {
                short.submit(move || i / 20);
            }
        }
        takes(&mut short, count / 20);
        takes(&mut long, count);
    };
    test();
    let _all = reserve(threads());
    test();
}

/// Without long jobs, the jobs start in the order in which they come, whatever their stream is.
fn order() {
    let _all = reserve(threads());
    let started = Arc::new(Mutex::new(Vec::new()));
    let mut streams: [Ordered<()>; 3] = Default::default();
    for i in 0..4 * threads() {
        let started = Arc::clone(&started);
        streams[[0, 0, 1, 2, 1][i % 5]].submit(move || started.lock().unwrap().push(i));
    }
    // Nobody but this thread runs them. The first one of the last stream has the number 3.
    streams[2].take();
    assert!(started.lock().unwrap().iter().copied().eq(0..4));
    streams[0].take();
    assert_eq!(started.lock().unwrap().len(), 4);
    while streams[1].take().is_some() {}
    let last = (0..4 * threads()).rfind(|i| [2, 4].contains(&(i % 5)));
    let last = last.unwrap().max(3);
    assert!(started.lock().unwrap().iter().copied().eq(0..=last));
}

fn streams_of_all_kinds() {
    thread::scope(|scope| {
        for seed in 10..13 {
            scope.spawn(move || use_streams(seed, &KINDS_OF_U64));
        }
    });
}
const KINDS_OF_U64: [fn() -> Ordered<u64>; 4] = [
    Ordered::new,
    Ordered::for_long_jobs,
    Ordered::new,
    Ordered::for_long_work_ahead,
];
