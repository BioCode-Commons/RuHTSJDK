//! Progress accounting with a callback in place of the abstract log method.
//! Mutable access serializes updates. Shared consumers can wrap the logger
//! in a Mutex. All counts and elapsed times use signed Java long arithmetic.
//!
//! A program calls `record` for everything that it reads or writes, and all but
//! one call in thousands print nothing. So these only count and note the position.
#![allow(non_snake_case)]

use super::{
    super::{SAMRecord, SAMRecordError},
    log::now_millis,
    ProgressLoggerInterface,
};
use std::sync::Arc;

type Sink<'a> = dyn FnMut(&[&str]) + Send + 'a;

/// Steps back on a contig after which the lines name the read.
const PRINT_READ_NAME_THRESHOLD: i64 = 1000;

// Equivalence: EQH-PROGRESS
pub struct AbstractProgressLogger<'a> {
    n: i32,
    verb: String,
    noun: String,
    start_time: i64,
    processed: i64,
    /// The next count that needs more than counting: the first record, which starts
    /// the clock of the period, and then each multiple of `n`.
    next: i64,
    last_start_time: i64,
    last_chrom: Option<Arc<str>>,
    last_pos: i32,
    /// Only for `log`, which has no record to ask.
    last_read_name: Option<String>,
    /// Whether the caller can call `log`.
    logs_rest: bool,
    count_non_increasing: i64,
    sink: Box<Sink<'a>>,
}

impl<'a> AbstractProgressLogger<'a> {
    /// A zero logging period would divide by zero on the first update.
    /// Validate it here so the progress interface can return plain booleans.
    pub fn new(
        noun: impl Into<String>,
        verb: impl Into<String>,
        n: i32,
        sink: impl FnMut(&[&str]) + Send + 'a,
    ) -> Result<Self, &'static str> {
        if n == 0 {
            return Err("/ by zero");
        }
        Ok(Self {
            n,
            verb: verb.into(),
            noun: noun.into(),
            start_time: now_millis(),
            processed: 0,
            next: 1,
            last_start_time: -1,
            last_chrom: None,
            last_pos: 0,
            last_read_name: None,
            logs_rest: true,
            count_non_increasing: 0,
            sink: Box::new(sink),
        })
    }

    /// For a caller that never calls [`log`](Self::log): save the work of remembering the last
    /// record for it. There is no counterpart in HTSJDK.
    pub fn withoutLog(mut self) -> Self {
        self.logs_rest = false;
        self
    }

    /// Print the line for the last record, whose read may have a name.
    #[cold]
    fn report(&mut self, read_name: Option<&str>) {
        let now = now_millis();
        let last_seconds = now.wrapping_sub(self.last_start_time) / 1000;
        self.last_start_time = now;
        let seconds = now.wrapping_sub(self.start_time) / 1000;
        let elapsed = format!(
            "{}:{}:{}",
            two_digits(seconds / 3600),
            two_digits(seconds / 60 % 60),
            two_digits(seconds % 60)
        );
        let period = Self::pad(&grouped(last_seconds), 4);
        let processed = Self::pad(&grouped(self.processed), 13);
        let read_info = match &self.last_chrom {
            None => "*/*".to_owned(),
            Some(chrom) => format!("{chrom}:{}", grouped(i64::from(self.last_pos))),
        };
        let name = match read_name {
            Some(value) if self.goes_back() => {
                format!(".  Last read name: {value}")
            }
            _ => String::new(),
        };
        let remaining = self.processed.wrapping_rem(i64::from(self.n));
        let count = grouped(if remaining == 0 {
            i64::from(self.n)
        } else {
            remaining
        });
        let noun = format!(" {}.  Elapsed time: ", self.noun);
        (self.sink)(&[
            &self.verb,
            " ",
            &processed,
            &noun,
            &elapsed,
            "s.  Time for last ",
            &count,
            ": ",
            &period,
            "s.  Last read position: ",
            &read_info,
            &name,
        ]);
    }

    /// Emit a partial period without resetting the total count.
    pub fn log(&mut self) -> bool {
        debug_assert!(self.logs_rest, "log() after withoutLog()");
        if self.processed.wrapping_rem(i64::from(self.n)) == 0 {
            return false;
        }
        let read_name = self.last_read_name.take();
        self.report(read_name.as_deref());
        self.last_read_name = read_name;
        true
    }

    fn goes_back(&self) -> bool {
        self.count_non_increasing > PRINT_READ_NAME_THRESHOLD
    }

    /// Note a position. `same` tells whether it is on the contig of the one before.
    #[inline]
    fn follow(&mut self, same: bool, position: i32) {
        if same && position < self.last_pos {
            self.count_non_increasing = self.count_non_increasing.wrapping_add(1);
        }
        self.last_pos = position;
    }
    #[inline]
    fn follow_record(&mut self, record: &SAMRecord) {
        // The records of a reader share the names of their contigs.
        let chrom = record.shared_reference_name();
        match &self.last_chrom {
            Some(last) if Arc::ptr_eq(last, chrom) => self.follow(true, record.getAlignmentStart()),
            _ => self.follow_other(record),
        }
    }
    #[inline(never)]
    fn follow_other(&mut self, record: &SAMRecord) {
        let chrom = record.shared_reference_name();
        if **chrom == *SAMRecord::NO_ALIGNMENT_REFERENCE_NAME {
            self.last_chrom = None;
            return self.follow(false, 0);
        }
        let same = self.last_chrom.as_ref() == Some(chrom);
        if !same {
            self.last_chrom = Some(Arc::clone(chrom));
        }
        self.follow(same, record.getAlignmentStart());
    }

    /// Count a record, and tell whether it completes a period.
    #[inline]
    fn count(&mut self) -> bool {
        self.processed = self.processed.wrapping_add(1);
        self.processed == self.next && self.arrive()
    }
    #[cold]
    fn arrive(&mut self) -> bool {
        if self.last_start_time == -1 {
            self.last_start_time = now_millis();
        }
        let n = i64::from(self.n).abs();
        let since = self.processed.rem_euclid(n);
        self.next = self.processed.wrapping_add(n - since);
        since == 0
    }

    /// The number of the record, counted from the next one, that prints the next line.
    /// There is no counterpart in HTSJDK.
    pub fn untilReport(&self) -> i64 {
        match self.processed {
            0 => i64::from(self.n).abs(),
            processed => self.next.wrapping_sub(processed),
        }
    }

    /// `record(String, int, String)` of the Java class.
    pub fn recordNamed(
        &mut self,
        chrom: Option<&str>,
        position: i32,
        read_name: Option<&str>,
    ) -> bool {
        let same = chrom.is_some() && chrom == self.last_chrom.as_deref();
        if !same {
            self.last_chrom = chrom.map(Arc::from);
        }
        self.follow(same, position);
        if self.logs_rest {
            replace_text(&mut self.last_read_name, read_name);
        }
        let due = self.count();
        if due {
            self.report(read_name);
        }
        due
    }

    #[inline]
    pub fn recordPosition(&mut self, chrom: Option<&str>, position: i32) -> bool {
        self.recordNamed(chrom, position, None)
    }

    /// The same as `count` calls of [`recordPosition`](Self::recordPosition) with these
    /// arguments. There is no counterpart in HTSJDK.
    pub fn recordRepeated(&mut self, count: i64, chrom: Option<&str>, position: i32) -> bool {
        if count <= 0 {
            return false;
        }
        // Only the first call can go back.
        let mut triggered = self.recordPosition(chrom, position);
        let mut left = count - 1;
        while left > 0 {
            let part = left.min(self.next.wrapping_sub(self.processed));
            left -= part;
            self.processed = self.processed.wrapping_add(part - 1);
            if self.count() {
                self.report(None);
                triggered = true;
            }
        }
        triggered
    }

    /// As in the Java class, a record whose read name cannot be read is an error and does
    /// not count.
    #[inline]
    pub fn record(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        record.checkReadName()?;
        Ok(self.recordReadable(record))
    }

    /// The same for a record whose name the caller has read.
    #[inline]
    pub(crate) fn recordReadable(&mut self, record: &SAMRecord) -> bool {
        let due = self.count();
        // The steps back count up to the limit, and the position of a record in a line or in
        // front of `log`.
        if due || self.logs_rest || !self.goes_back() {
            self.follow_record(record);
        }
        if self.logs_rest && self.goes_back() {
            replace_text(&mut self.last_read_name, record.getReadName());
        }
        if due {
            self.report_record(record);
        }
        due
    }
    #[cold]
    fn report_record(&mut self, record: &SAMRecord) {
        // To look up a name means to decode it.
        let named = self.goes_back();
        self.report(named.then(|| record.getReadName()).flatten());
    }
    pub fn recordAll(&mut self, records: &[SAMRecord]) -> Result<bool, SAMRecordError> {
        ProgressLoggerInterface::recordAll(self, records)
    }
    pub fn getCount(&self) -> i64 {
        self.processed
    }
    pub fn getElapsedSeconds(&self) -> i64 {
        now_millis().wrapping_sub(self.start_time) / 1000
    }
    pub fn reset(&mut self) {
        self.start_time = now_millis();
        self.processed = 0;
        self.next = 1;
        self.last_start_time = -1;
        self.last_chrom = None;
        self.last_pos = 0;
        self.last_read_name = None;
        self.count_non_increasing = 0;
    }
    pub fn pad(input: &str, length: i32) -> String {
        let width = length
            .wrapping_sub(input.encode_utf16().count() as i32)
            .max(0);
        let mut result = " ".repeat(width as usize);
        result.push_str(input);
        result
    }
}

impl ProgressLoggerInterface for AbstractProgressLogger<'_> {
    fn recordPosition(&mut self, chrom: Option<&str>, position: i32) -> bool {
        Self::recordPosition(self, chrom, position)
    }
    fn record(&mut self, record: &SAMRecord) -> Result<bool, SAMRecordError> {
        Self::record(self, record)
    }
    fn reset(&mut self) {
        Self::reset(self);
    }
}

fn replace_text(target: &mut Option<String>, value: Option<&str>) {
    match (target.as_mut(), value) {
        (Some(old), Some(new)) => new.clone_into(old),
        _ => *target = value.map(str::to_owned),
    }
}
fn grouped(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut result = String::with_capacity(digits.len() + 7);
    if value < 0 {
        result.push('-');
    }
    for (index, number) in digits.chars().enumerate() {
        if index != 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(',');
        }
        result.push(number);
    }
    result
}
fn two_digits(value: i64) -> String {
    if value < 0 {
        format!("-{:02}", value.unsigned_abs())
    } else {
        format!("{value:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        htsjdk::samtools::{SAMFileHeader, SAMSequenceRecord},
        testing::{rounds, Random},
    };
    use std::sync::mpsc::{channel, Receiver};

    /// The statements of the Java class, without the times.
    #[derive(Default)]
    struct Java {
        n: i64,
        processed: i64,
        last_chrom: Option<String>,
        last_pos: i32,
        last_read_name: Option<String>,
        count_non_increasing: i64,
    }
    impl Java {
        fn line(&self) -> String {
            let position = match &self.last_chrom {
                None => "*/*".to_owned(),
                Some(chrom) => format!("{chrom}:{}", grouped(i64::from(self.last_pos))),
            };
            let name = match &self.last_read_name {
                Some(name) if self.count_non_increasing > 1000 => {
                    format!(".  Last read name: {name}")
                }
                _ => String::new(),
            };
            let rest = self.processed % self.n;
            let n = if rest == 0 { self.n } else { rest };
            format!(
                "Did {:>13} things.  {}  {position}{name}",
                grouped(self.processed),
                grouped(n)
            )
        }
        fn log(&self) -> Option<String> {
            (self.processed % self.n != 0).then(|| self.line())
        }
        fn record(&mut self, chrom: Option<&str>, pos: i32, name: Option<&str>) -> Option<String> {
            if chrom.is_some() && chrom == self.last_chrom.as_deref() && pos < self.last_pos {
                self.count_non_increasing += 1;
            } else {
                self.last_chrom = chrom.map(str::to_owned);
            }
            self.last_pos = pos;
            self.last_read_name = name.map(str::to_owned);
            self.processed += 1;
            (self.processed % self.n == 0).then(|| self.line())
        }
    }

    fn logger(n: i32) -> (AbstractProgressLogger<'static>, Receiver<String>) {
        let (sender, lines) = channel();
        let sink = move |parts: &[&str]| {
            // Without the elapsed time and the time of the period.
            assert_eq!(
                parts[5..10]
                    .join("")
                    .replace(parts[6], "N")
                    .replace(parts[8], "T"),
                "s.  Time for last N: Ts.  Last read position: "
            );
            let noun = parts[3].strip_suffix("Elapsed time: ").unwrap();
            let line = [
                parts[0], parts[1], parts[2], noun, parts[6], "  ", parts[10], parts[11],
            ];
            sender.send(line.concat()).unwrap();
        };
        let logger = AbstractProgressLogger::new("things", "Did", n, sink).unwrap();
        (logger, lines)
    }

    fn header() -> Arc<SAMFileHeader> {
        let mut header = SAMFileHeader::new();
        for name in ["1", "2"] {
            let contig = SAMSequenceRecord::new(name, 1 << 20).unwrap();
            header.addSequence(contig).unwrap();
        }
        Arc::new(header)
    }

    /// Any calls print the lines of the Java class, with and without the work for `log`.
    #[test]
    fn lines_are_those_of_the_java_class() {
        let header = header();
        for seed in 0..rounds(12) as u64 {
            let mut random = Random::new(seed);
            let n = random.pick(&[1, 2, 7, 10, 1000, -3, i32::MIN]);
            let logs = random.one_in(2);
            // Sorted input never reaches the limit of 1000 steps back.
            let sorted = random.one_in(3);
            let mut java = Java {
                n: i64::from(n),
                ..Java::default()
            };
            let (mut native, lines) = logger(n);
            if !logs {
                native = native.withoutLog();
            }
            let mut record = SAMRecord::new(Arc::clone(&header));
            for step in 0..5000 {
                let chrom = match random.below(20) {
                    0 => None,
                    1 => Some("2"),
                    _ => Some("1"),
                };
                let pos = if sorted {
                    step
                } else {
                    random.below(5000) as i32
                };
                let name = format!("read{step}");
                let expected: Vec<String> = match random.below(40) {
                    0 if logs => {
                        assert_eq!(native.log(), java.log().is_some());
                        java.log().into_iter().collect()
                    }
                    1 => {
                        let count = random.pick(&[-1, 0, 1, 2, 13, 2500]);
                        let calls = (0..count).filter_map(|_| java.record(chrom, pos, None));
                        let expected: Vec<_> = calls.collect();
                        let due = native.recordRepeated(count, chrom, pos);
                        assert_eq!(due, !expected.is_empty());
                        expected
                    }
                    2 => {
                        let expected = java.record(chrom, pos, None);
                        assert_eq!(native.recordPosition(chrom, pos), expected.is_some());
                        expected.into_iter().collect()
                    }
                    3 => {
                        let expected = java.record(chrom, pos, Some(&name));
                        let due = native.recordNamed(chrom, pos, Some(&name));
                        assert_eq!(due, expected.is_some());
                        expected.into_iter().collect()
                    }
                    _ => {
                        record.setReferenceName(chrom.unwrap_or("*")).unwrap();
                        record.setAlignmentStart(pos);
                        record.setReadName(name.as_str());
                        let place = if chrom.is_some() { pos } else { 0 };
                        let expected = java.record(chrom, place, Some(&name));
                        assert_eq!(native.record(&record).unwrap(), expected.is_some());
                        expected.into_iter().collect()
                    }
                };
                assert_eq!(
                    lines.try_iter().collect::<Vec<_>>(),
                    expected,
                    "{seed} {step}"
                );
                assert_eq!(native.getCount(), java.processed);
                let period = java.n.abs();
                let next =
                    (1..=period.min(1000)).find(|left| (java.processed + left) % period == 0);
                assert!(next.is_none_or(|next| next == native.untilReport()));
            }
            assert!(sorted || java.count_non_increasing > 1000, "{seed}");
            native.reset();
            assert_eq!(
                (native.getCount(), native.untilReport()),
                (0, i64::from(n).abs())
            );
            let reset = Java {
                n: i64::from(n),
                ..Java::default()
            }
            .record(Some("1"), 5, None);
            assert_eq!(native.recordPosition(Some("1"), 5), reset.is_some());
        }
    }

    /// The clock of the first period starts with the first record, not with the logger.
    #[test]
    fn the_first_record_starts_the_clock() {
        let (sender, times) = channel();
        let sink = move |parts: &[&str]| sender.send([parts[4], parts[8]].join(" ")).unwrap();
        let mut progress = AbstractProgressLogger::new("things", "Did", 2, sink).unwrap();
        progress.start_time -= 3_725_000;
        progress.recordPosition(None, 0);
        progress.last_start_time -= 2_000;
        progress.recordPosition(None, 0);
        progress.recordRepeated(2, None, 0);
        assert_eq!(
            times.try_iter().collect::<Vec<_>>(),
            ["01:02:05    2", "01:02:05    0"]
        );
        assert_eq!(progress.getElapsedSeconds(), 3725);
    }
}
