//! Progress accounting with a callback in place of the abstract log method.
//! Mutable access serializes updates. Shared consumers can wrap the logger
//! in a Mutex. All counts and elapsed times use signed Java long arithmetic.
#![allow(non_snake_case)]

use super::{super::SAMRecord, log::now_millis, ProgressLoggerInterface};

type Sink<'a> = dyn FnMut(&[&str]) + Send + 'a;

pub struct AbstractProgressLogger<'a> {
    n: i32,
    verb: String,
    noun: String,
    start_time: i64,
    processed: i64,
    last_start_time: i64,
    last_chrom: Option<String>,
    last_pos: i32,
    last_read_name: Option<String>,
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
            last_start_time: -1,
            last_chrom: None,
            last_pos: 0,
            last_read_name: None,
            count_non_increasing: 0,
            sink: Box::new(sink),
        })
    }

    fn report(&mut self) {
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
        let name = match &self.last_read_name {
            Some(value) if self.count_non_increasing > 1000 => {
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
        if self.processed.wrapping_rem(i64::from(self.n)) == 0 {
            return false;
        }
        self.report();
        true
    }

    pub fn recordNamed(
        &mut self,
        chrom: Option<&str>,
        position: i32,
        read_name: Option<&str>,
    ) -> bool {
        if chrom.is_some() && chrom == self.last_chrom.as_deref() && position < self.last_pos {
            self.count_non_increasing = self.count_non_increasing.wrapping_add(1);
        } else {
            replace_text(&mut self.last_chrom, chrom);
        }
        self.last_pos = position;
        replace_text(&mut self.last_read_name, read_name);
        if self.last_start_time == -1 {
            self.last_start_time = now_millis();
        }
        self.processed = self.processed.wrapping_add(1);
        if self.processed.wrapping_rem(i64::from(self.n)) != 0 {
            return false;
        }
        self.report();
        true
    }

    pub fn recordPosition(&mut self, chrom: Option<&str>, position: i32) -> bool {
        self.recordNamed(chrom, position, None)
    }
    pub fn record(&mut self, record: &SAMRecord) -> bool {
        if record.getReferenceName() == SAMRecord::NO_ALIGNMENT_REFERENCE_NAME {
            self.recordNamed(None, 0, record.getReadName())
        } else {
            self.recordNamed(
                Some(record.getReferenceName()),
                record.getAlignmentStart(),
                record.getReadName(),
            )
        }
    }
    pub fn recordAll(&mut self, records: &[SAMRecord]) -> bool {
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
    fn record(&mut self, record: &SAMRecord) -> bool {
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
