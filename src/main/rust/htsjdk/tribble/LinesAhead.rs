//! Records of a sequential scan over lines, decoded ahead on the pool. There is
//! no counterpart in HTSJDK. The calling thread reads the input with the same
//! requests as a line reader and cuts it behind the end of a line. The pool finds
//! the lines and decodes them. A record that isn't certain, and everything else
//! that a line can change, waits until it is the turn of the line.

use crate::htsjdk::samtools::util::{
    buffered_line_reader::decode_utf8,
    parallelism::{in_job, one_cache, threads, Ordered},
};
use std::{
    io,
    ops::Range,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, MutexGuard,
    },
    thread::{self, ThreadId},
};

/// The text that a job gets, in bytes, unless a line is longer.
const BLOCK: usize = 32 * 1024;
/// SynchronousLineReader refills in pieces of this size.
const REFILL: usize = 8192;
/// Even an input made of just newlines must not reserve a record per byte.
const MAX_RECORDS: usize = 512;
/// Two scans can advance together. Further readers proceed synchronously.
static SCANS: AtomicUsize = AtomicUsize::new(0);
/// So many blocks the calling thread decodes itself after one with mostly uncertain records.
/// The next blocks tell whether the pool helps again.
pub(crate) const PAUSE: usize = if cfg!(test) { 3 } else { 256 };
/// Records that a scan decodes itself first. Most programs that stop early do so before.
pub(crate) const FIRST: usize = 100;

/// Lines in a row.
#[derive(Default)]
pub(crate) struct Lines {
    text: String,
    places: Vec<Range<usize>>,
}
impl Lines {
    /// Find the lines in bytes that end behind a line or at the end of the input.
    fn new(bytes: Vec<u8>, start: usize) -> Self {
        let mut places = Vec::with_capacity((bytes.len() / 128).min(MAX_RECORDS));
        let mut begin = start;
        while begin < bytes.len() {
            let rest = &bytes[begin..];
            let length = memchr::memchr2(b'\r', b'\n', rest).unwrap_or(rest.len());
            places.push(begin..begin + length);
            let end = &rest[length..];
            begin += length + if end.starts_with(b"\r\n") { 2 } else { 1 };
        }
        let text = String::from_utf8(bytes).unwrap_or_else(|error| {
            let bytes = error.as_bytes();
            let mut text = String::with_capacity(bytes.len());
            for place in &mut places {
                let start = text.len();
                text.push_str(&decode_utf8(bytes[place.clone()].to_vec()));
                *place = start..text.len();
            }
            text
        });
        Self { text, places }
    }
    pub fn get(&self, index: usize) -> &str {
        &self.text[self.places[index].clone()]
    }
    pub fn len(&self) -> usize {
        self.places.len()
    }
}

/// The records of some lines, as far as they are certain. This runs on the pool, and
/// must not read or change what a line before can change.
pub(crate) type Job<T> = Box<dyn FnOnce(&Lines) -> (Vec<Option<T>>, Kept) + Send>;
/// Other references to the memory of the records.
pub(crate) type Kept = Box<dyn Send>;

/// The decoder of a scan.
pub(crate) trait LineDecoder<T> {
    fn job(&mut self) -> Job<T>;
    /// Change what `decode` of this line changes in the codec.
    fn pass(&self, lines: &Arc<Lines>, index: usize, record: &mut T);
    fn decode(&self, line: &str) -> io::Result<Option<T>>;
}

// Equivalence: EQH-VCF-AHEAD
struct Decoded<T> {
    lines: Arc<Lines>,
    records: Vec<Option<T>>,
}
impl<T> Decoded<T> {
    /// Lines that the calling thread decodes.
    fn undecoded(bytes: Vec<u8>, start: usize) -> Self {
        Self {
            lines: Arc::new(Lines::new(bytes, start)),
            records: Vec::new(),
        }
    }
    fn mostly_uncertain(&self) -> bool {
        2 * self.records.iter().flatten().count() < self.lines.len()
    }
}

// Equivalence: EQH-VCF-AHEAD
/// What records leave behind goes back to the thread that made it. The malloc of glibc
/// takes a lock for memory of another thread, and two threads that do so all the time
/// stop each other.
#[derive(Clone, Default)]
struct Returned(Arc<Mutex<Vec<(ThreadId, Kept)>>>);
impl Returned {
    fn lock(&self) -> MutexGuard<'_, Vec<(ThreadId, Kept)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Free what this thread made, and the oldest parts of others if there are too many.
    fn free(&self) {
        let this = thread::current().id();
        let mut all = self.lock();
        // With two scans alternating, another thread may take several
        // batches before this thread gets its next turn on this scan.
        let many = all.len().saturating_sub(2 * threads().min(8));
        let mut n = 0;
        let own: Vec<_> = all
            .extract_if(.., |(id, _)| {
                n += 1;
                *id == this || n <= many
            })
            .collect();
        drop(all);
        drop(own);
    }
}

// Equivalence: EQH-VCF-AHEAD
/// Ordered work and deferred drops shared by text lines and binary frames.
pub(crate) struct Batches<T> {
    queue: Ordered<(T, (ThreadId, Kept))>,
    /// Batches that still don't go to the pool.
    pause: usize,
    kept: Option<(ThreadId, Kept)>,
    returned: Returned,
}
impl<T: Send + 'static> Batches<T> {
    pub(crate) fn new() -> Self {
        Self {
            queue: Ordered::new(),
            pause: 0,
            kept: None,
            returned: Returned::default(),
        }
    }
    fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
    /// Whether no job may be added to those in the queue.
    pub(crate) fn full(&self) -> bool {
        self.pause > 0 || self.queue.is_full() || self.queue.len() >= 6
    }
    /// The records of a batch were mostly uncertain, so the pool pauses.
    pub(crate) fn pause(&mut self) {
        self.pause = PAUSE;
    }
    /// Whether the calling thread decodes the next batch itself. It has to ask once for each.
    pub(crate) fn skip(&mut self) -> bool {
        let skip = self.pause > 0 && self.is_empty();
        self.pause -= usize::from(skip);
        skip
    }
    pub(crate) fn submit(&mut self, job: impl FnOnce() -> (T, Kept) + Send + 'static) {
        let returned = self.returned.clone();
        self.queue.submit(move || {
            returned.free();
            let (batch, kept) = job();
            (batch, (thread::current().id(), kept))
        });
    }
    pub(crate) fn take(&mut self) -> Option<T> {
        let (batch, kept) = self.queue.take()?;
        // The caller can still have the last record of the previous batch.
        if let Some(previous) = self.kept.replace(kept) {
            self.returned.lock().push(previous);
        }
        Some(batch)
    }
}

// Equivalence: EQH-VCF-AHEAD
pub(crate) struct LinesAhead<T: Send + 'static> {
    decoder: Box<dyn LineDecoder<T>>,
    jobs: Batches<Decoded<T>>,
    /// Lines that didn't go to the pool. There is no job while this has some.
    direct: Option<Decoded<T>>,
    lines: Arc<Lines>,
    records: std::vec::IntoIter<Option<T>>,
    index: usize,
    /// What was read behind the last end of a line.
    rest: Vec<u8>,
    /// The last line ended with CR, so that a following LF belongs to it.
    skip_lf: bool,
    end: Option<io::Result<()>>,
    /// The source reads a line before it returns the one before.
    peeks: bool,
}

// Equivalence: EQH-VCF-AHEAD
/// Whether the processors are such that a scan decodes ahead.
pub(crate) fn usable() -> bool {
    threads() > 1 && one_cache()
}

// Equivalence: EQH-VCF-AHEAD
/// A scan takes its place without waiting, and gives it back even on early close.
pub(super) struct Start(usize);
impl Start {
    pub(super) fn for_file(path: &str) -> Option<Self> {
        if !usable() || in_job() {
            return None;
        }
        if !super::util::local_path(path).ok()?.is_file() {
            return None;
        }
        SCANS
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < 2).then_some(n + 1)
            })
            .ok()?;
        Some(Self(0))
    }

    /// The serial prefix fixes the number of columns and samples. Header lines do not count.
    pub(super) fn is_due(&mut self) -> bool {
        self.0 = self.0.saturating_add(1);
        self.0 == FIRST
    }
}
impl Drop for Start {
    fn drop(&mut self) {
        SCANS.fetch_sub(1, Ordering::Relaxed);
    }
}

type More<'a> = &'a mut dyn FnMut(&mut Vec<u8>) -> io::Result<bool>;

/// The records of a scan that goes on ahead.
pub trait RecordsAhead<T> {
    /// The record of the next line, or None at the end. `more` appends bytes of the source.
    /// `failed` changes an error of the decoder, for which it gets the line.
    fn next(
        &mut self,
        more: More<'_>,
        failed: &dyn Fn(io::Error, &str) -> io::Error,
    ) -> io::Result<Option<Option<T>>>;
}

impl<T: Send + 'static> LinesAhead<T> {
    pub fn new(decoder: Box<dyn LineDecoder<T>>, peeks: bool) -> Self {
        Self {
            decoder,
            jobs: Batches::new(),
            direct: None,
            lines: Arc::default(),
            records: Vec::new().into_iter(),
            index: 0,
            rest: Vec::new(),
            skip_lf: false,
            end: None,
            peeks,
        }
    }

    /// Whether no lines wait behind the present ones.
    fn is_empty(&self) -> bool {
        self.direct.is_none() && self.jobs.is_empty()
    }

    // Equivalence: EQH-VCF-AHEAD
    /// When a line exceeds the batch size, stop as soon as we know this.
    /// Resume only when the iterator would have to read that line itself.
    fn read(&mut self, more: More<'_>) {
        let mut bytes = std::mem::take(&mut self.rest);
        if bytes.capacity() < BLOCK + REFILL {
            bytes.reserve_exact(BLOCK + REFILL - bytes.len());
        }
        let mut searched = 0;
        let last = loop {
            // The rest has no end of a line.
            if bytes.len() >= BLOCK {
                if let Some(last) = memchr::memrchr2(b'\r', b'\n', &bytes[searched..]) {
                    break Some(searched + last);
                }
                if !self.jobs.is_empty() {
                    self.rest = bytes;
                    return;
                }
                searched = bytes.len();
            }
            match more(&mut bytes) {
                Ok(true) => {}
                Ok(false) => {
                    self.end = Some(Ok(()));
                    break None;
                }
                Err(error) => {
                    self.end = Some(Err(error));
                    let last = memchr::memrchr2(b'\r', b'\n', &bytes);
                    bytes.truncate(last.map_or(0, |last| last + 1));
                    break None;
                }
            }
        };
        let start = usize::from(self.skip_lf && bytes.first() == Some(&b'\n'));
        if !bytes.is_empty() {
            self.skip_lf = false;
        }
        if let Some(last) = last {
            self.rest = bytes.split_off(last + 1);
            self.skip_lf = bytes[last] == b'\r' && self.rest.is_empty();
        }
        if start >= bytes.len() {
            return;
        }
        if self.jobs.skip() {
            self.direct = Some(Decoded::undecoded(bytes, start));
        } else {
            let decode = self.decoder.job();
            let ordinary = bytes.len() > BLOCK + REFILL;
            self.jobs.submit(move || {
                let lines = Arc::new(Lines::new(bytes, start));
                let (records, kept) = if ordinary || lines.len() > MAX_RECORDS {
                    (Vec::new(), Box::new(()) as Kept)
                } else {
                    decode(&lines)
                };
                (Decoded { lines, records }, kept)
            });
        }
    }
}
impl<T: Send + 'static> RecordsAhead<T> for LinesAhead<T> {
    // Equivalence: EQH-VCF-AHEAD
    fn next(
        &mut self,
        more: More<'_>,
        failed: &dyn Fn(io::Error, &str) -> io::Error,
    ) -> io::Result<Option<Option<T>>> {
        loop {
            if self.peeks && self.index + 1 == self.lines.len() {
                while self.is_empty() && self.end.is_none() {
                    self.read(more);
                }
                if self.is_empty() && matches!(self.end, Some(Err(_))) {
                    self.index += 1;
                }
            }
            if self.index < self.lines.len() {
                let index = self.index;
                self.index += 1;
                if let Some(Some(mut record)) = self.records.next() {
                    self.decoder.pass(&self.lines, index, &mut record);
                    return Ok(Some(Some(record)));
                }
                let line = self.lines.get(index);
                let record = self.decoder.decode(line);
                return record.map(Some).map_err(|error| failed(error, line));
            }
            self.lines = Arc::default();
            while self.end.is_none()
                && self.direct.is_none()
                && (self.jobs.is_empty() || !self.jobs.full() && self.rest.len() < BLOCK)
            {
                self.read(more);
            }
            let decoded = match self.direct.take() {
                Some(lines) => lines,
                None => match self.jobs.take() {
                    Some(decoded) => {
                        if decoded.mostly_uncertain() {
                            self.jobs.pause();
                        }
                        decoded
                    }
                    None => return self.end.replace(Ok(())).unwrap_or(Ok(())).map(|()| None),
                },
            };
            self.index = 0;
            self.lines = decoded.lines;
            self.records = decoded.records.into_iter();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::tribble::readers::{LineIteratorImpl, LineReader, SynchronousLineReader};
    use std::io::Read;

    /// SplitMix64
    struct Random(u64);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) % n as u64) as usize
        }
    }

    /// Pieces of any size, and an error at the end or not.
    struct Input {
        bytes: Vec<u8>,
        at: usize,
        fails: bool,
        random: Random,
    }
    impl Read for Input {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let left = self.bytes.len() - self.at;
            if left == 0 && std::mem::take(&mut self.fails) {
                return Err(io::Error::other("damaged"));
            }
            let most = [1, 7, 8192][self.random.below(3)].min(buffer.len());
            let n = left.min(1 + self.random.below(most));
            buffer[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }

    /// Lines with `?` are uncertain, those with `!` are errors, and those with `#` no records.
    /// The state is the number of lines so far.
    #[derive(Default)]
    struct Counter(AtomicUsize);
    impl LineDecoder<String> for Arc<Counter> {
        fn job(&mut self) -> Job<String> {
            let certain = |line: &str| !line.contains(['?', '!', '#']);
            let decode = move |line: &str| certain(line).then(|| line.to_owned());
            Box::new(move |lines| {
                let records = (0..lines.len()).map(|n| decode(lines.get(n))).collect();
                (records, Box::new(()) as Kept)
            })
        }
        fn pass(&self, lines: &Arc<Lines>, index: usize, record: &mut String) {
            assert_eq!(lines.get(index), record);
            self.0.fetch_add(1, Ordering::Relaxed);
        }
        fn decode(&self, line: &str) -> io::Result<Option<String>> {
            let count = self.0.fetch_add(1, Ordering::Relaxed);
            if line.contains('!') {
                return Err(io::Error::other(format!("{count} {line}")));
            }
            Ok((!line.contains('#')).then(|| line.to_owned()))
        }
    }

    type Step = (Result<Option<Option<String>>, String>, usize);
    fn steps(
        mut next: impl FnMut() -> io::Result<Option<Option<String>>>,
        count: &Counter,
    ) -> Vec<Step> {
        let mut steps = Vec::new();
        loop {
            let step = next().map_err(|error| error.to_string());
            let last = matches!(step, Ok(None) | Err(_));
            steps.push((step, count.0.load(Ordering::Relaxed)));
            if last {
                return steps;
            }
        }
    }

    fn compare(bytes: &[u8], fails: bool, seed: u64) {
        let input = || Input {
            bytes: bytes.to_vec(),
            at: 0,
            fails,
            random: Random(seed),
        };
        for peeks in [false, true] {
            let mut lines = LineIteratorImpl::new(SynchronousLineReader::new(input()));
            let mut reader = SynchronousLineReader::new(input());
            let count = Arc::<Counter>::default();
            let next = || {
                let line = match peeks {
                    true if !lines.hasNext()? => None,
                    true => Some(lines.nextLine()?),
                    false => reader.readLine()?,
                };
                line.map(|line| count.decode(&line)).transpose()
            };
            let expected = steps(next, &count);

            let mut lines = LineIteratorImpl::new(SynchronousLineReader::new(input()));
            let mut reader = SynchronousLineReader::new(input());
            let count = Arc::new(Counter::default());
            let mut ahead = LinesAhead::new(Box::new(count.clone()), peeks);
            // Some lines were read before.
            let first = seed as usize % 3;
            let mut before = 0;
            let next = || {
                before += 1;
                if before > first {
                    if before == first + 1 && peeks && !lines.hasNext()? {
                        return Ok(None);
                    }
                    let mut more = |bytes: &mut Vec<u8>| match peeks {
                        true => lines.readMore(bytes),
                        false => reader.readMore(bytes),
                    };
                    return ahead.next(&mut more, &|error, _| error);
                }
                let line = match peeks {
                    true if !lines.hasNext()? => None,
                    true => Some(lines.nextLine()?),
                    false => reader.readLine()?,
                };
                line.map(|line| count.decode(&line)).transpose()
            };
            let actual = steps(next, &count);
            assert!(expected == actual, "{seed} {peeks} {fails}");
        }
    }

    #[test]
    fn the_same_records_and_errors_as_line_by_line() {
        for seed in 0..200 {
            let mut random = Random(seed);
            let mut bytes = Vec::new();
            let ends: &[&[u8]] = &[b"\n", b"\r", b"\r\n", b"\n\r", b"\n\n"];
            let single = random.below(ends.len() + 1);
            let longest = [3, 90, 9000, 200_000][random.below(4)];
            let odd = [0, 1, 3, 200][random.below(4)];
            let most = [5, 300, 3000][random.below(3)].min(4_000_000 / longest);
            for _ in 0..random.below(most) {
                let length = random.below(longest);
                bytes.extend((0..length).map(|_| b'a' + random.below(26) as u8));
                if odd > 0 && random.below(odd) == 0 {
                    let texts: &[&[u8]] =
                        &[b"?", b"#", b"\xff\xc3", "\u{e9}\u{4e00}".as_bytes(), b"!"];
                    let kinds = texts.len() - usize::from(random.below(8) > 0);
                    bytes.extend_from_slice(texts[random.below(kinds)]);
                }
                bytes.extend_from_slice(ends.get(single).unwrap_or(&ends[random.below(3)]));
            }
            if random.below(2) == 0 {
                bytes.extend_from_slice(b"last");
            }
            compare(&bytes, random.below(3) == 0, seed);
        }
    }

    #[test]
    fn a_scan_that_starts_in_a_job_stays_there() {
        let file = std::env::current_exe().unwrap();
        let mut jobs = Ordered::new();
        jobs.submit(move || Start::for_file(file.to_str().unwrap()).is_none());
        assert_eq!(jobs.take(), Some(true));
    }

    #[test]
    fn dropping_a_scan_with_pending_jobs() {
        let line = "line ".repeat(20);
        let bytes = format!("{line}\n").repeat(10_000);
        let mut reader = SynchronousLineReader::new(bytes.as_bytes());
        let mut ahead = LinesAhead::new(Box::new(Arc::<Counter>::default()), false);
        let next = ahead.next(&mut |bytes| reader.readMore(bytes), &|error, _| error);
        assert_eq!(next.unwrap(), Some(Some(line)));
        assert!(!ahead.jobs.is_empty() && ahead.jobs.queue.len() <= 2 * threads());
        assert_eq!(ahead.jobs.pause, 0);
    }

    #[test]
    fn the_pool_pauses_while_its_records_are_uncertain() {
        let uncertain = format!("{}?\n", "line ".repeat(20));
        let bytes = uncertain.repeat(4_000) + &uncertain.replace('?', "").repeat(4_000);
        let mut reader = SynchronousLineReader::new(bytes.as_bytes());
        let mut ahead = LinesAhead::new(Box::new(Arc::<Counter>::default()), false);
        let mut pauses = Vec::new();
        loop {
            let next = ahead.next(&mut |bytes| reader.readMore(bytes), &|error, _| error);
            if next.unwrap().is_none() {
                break;
            }
            assert!(ahead.direct.is_none());
            pauses.push(ahead.jobs.pause);
        }
        assert_eq!(pauses.len(), 8_000);
        assert_eq!(pauses[0], PAUSE);
        assert!(pauses.contains(&0) && pauses.ends_with(&[0; 1_000]));
    }
}
