//! A single read-only overlap query on a stable, coordinate ordered local BAM.
//! The index, header, and the locus iterator all stay on the caller.
use super::{
    util::{parallelism::Ordered, BlockCompressedInputStream, CloseableIterator},
    BAMFileIterator, BAMFileReader, BAMFileReaderError, BAMQueryMultipleIntervalsIteratorFilter,
    BAMRecord, BAMRecordCodec, IntervalComparison, QueryInterval, SAMFileHeader, SAMRecord,
    SamReadIterator, SamReaderError, ValidationStringency,
};
use std::{collections::VecDeque, path::PathBuf, sync::Arc};

type Position = (i32, i32);
type Result<T> = std::result::Result<T, SamReaderError>;

struct Input {
    path: PathBuf,
    header: Arc<SAMFileHeader>,
    intervals: Vec<QueryInterval>,
    policy: ValidationStringency,
}

struct Span {
    first: Position,
    last: Position,
    matches: VecDeque<Box<SAMRecord>>,
}

// Equivalence: EQH-SPARSE-BAM
/// No speculative EOF warnings, unbounded frame allocations or deferred errors.
/// A refusal leaves the original reader untouched, including all its lazy fields.
fn frame(
    stream: &mut BlockCompressedInputStream<'_>,
    header: &Arc<SAMFileHeader>,
    last: Option<Box<SAMRecord>>,
    scratch: &mut Vec<u8>,
) -> Option<(BAMRecord, usize)> {
    if let Some((fixed, data)) = stream.takeBuffered(|bytes| {
        let (fixed, data, rest) = BAMRecordCodec::checked_frame(bytes)?;
        Some((bytes.len() - rest.len(), (fixed, data)))
    }) {
        let record = BAMRecordCodec::decode_after(last, header, fixed, data);
        return Some((record.ok()?, data.len()));
    }
    let mut prefix = [0; 4];
    if stream.readBuffer(&mut prefix).ok()? != 4 {
        return None;
    }
    let length = i32::from_le_bytes(prefix);
    if !(32..=65536).contains(&length) {
        return None;
    }
    scratch.resize(length as usize, 0);
    if stream.readBuffer(scratch).ok()? != length {
        return None;
    }
    let (fixed, data) = scratch.split_first_chunk::<32>()?;
    let record = BAMRecordCodec::decode_after(last, header, fixed, data);
    Some((record.ok()?, data.len()))
}

// Equivalence: EQH-SPARSE-BAM
fn scan(input: &Input, start: i64, end: i64) -> Option<Span> {
    let mut stream = BlockCompressedInputStream::fromFile(&input.path).ok()?;
    stream.refuse_large_members();
    stream.seek(start).ok()?;
    if stream.tryFilePointer().ok()? != start {
        return None;
    }
    // The record before this one, if it is not among the matches
    let mut dropped = None;
    let mut scratch = Vec::new();
    let mut first = None;
    let mut last = (i32::MIN, i32::MIN);
    let mut matches = VecDeque::new();
    let mut retained = 0;
    let mut intervals = input.intervals.as_slice();
    while stream.tryFilePointer().ok()? < end {
        let (mut record, size) = frame(&mut stream, &input.header, dropped.take(), &mut scratch)?;
        record.setValidationStringency(input.policy);
        if input.policy == ValidationStringency::STRICT
            && SAMRecord::validateFields(&mut record, true).ok()?.is_some()
        {
            return None;
        }
        let pos = (record.getReferenceIndex().ok()?, record.getAlignmentStart());
        if pos < last {
            return None;
        }
        if first.is_none() {
            first = Some(pos);
            // Every interval passed in the preceding spans is also BEFORE this record.
            let passed = intervals.partition_point(|q| (q.referenceIndex, q.end) < pos);
            intervals = &intervals[passed..];
        }
        last = pos;
        dropped = loop {
            // Exhaustion here could stop the original query before a later error.
            let interval = intervals.first()?;
            match BAMQueryMultipleIntervalsIteratorFilter::compareIntervalToBAMRecord(
                interval,
                &mut record,
            )
            .ok()?
            {
                IntervalComparison::BEFORE => intervals = &intervals[1..],
                IntervalComparison::AFTER => break Some(record.into_last()),
                IntervalComparison::CONTAINED | IntervalComparison::OVERLAPPING => {
                    retained += size;
                    if retained > 512 * 1024 || matches.len() == 1024 {
                        return None;
                    }
                    matches.push_back(record.into_boxed_reader_record());
                    break None;
                }
            }
        };
    }
    Some(Span {
        first: first?,
        last,
        matches,
    })
}

struct Query<'r, 'a> {
    reader: Option<&'r mut BAMFileReader<'a>>,
    input: Arc<Input>,
    pointers: Vec<i64>,
    submitted: usize,
    jobs: Ordered<Option<Span>>,
    last: Option<Position>,
    ready: VecDeque<Box<SAMRecord>>,
    delivered: usize,
    serial: Option<BAMFileIterator<'r, 'a>>,
}

impl Query<'_, '_> {
    // Equivalence: EQH-SPARSE-BAM
    fn fill(&mut self, need: usize) -> Result<()> {
        while self.ready.len() < need && self.serial.is_none() {
            while !self.jobs.is_full() && self.submitted < self.pointers.len() {
                let input = self.input.clone();
                let start = self.pointers[self.submitted];
                let end = self.pointers[self.submitted + 1];
                self.submitted += 2;
                self.jobs.submit(move || scan(&input, start, end));
            }
            let Some(result) = self.jobs.take() else {
                break;
            };
            if let Some(span) =
                result.filter(|span| self.last.is_none_or(|prev| prev <= span.first))
            {
                self.last = Some(span.last);
                self.ready.extend(span.matches);
                continue;
            }
            // Only successfully returned matches are skipped. The ordinary query
            // sees every error at its original ordinal, on a fresh record.
            self.jobs = Ordered::new();
            self.ready.clear();
            let Some(reader) = self.reader.take() else {
                break;
            };
            let mut serial =
                reader.createIndexIterator(&self.input.intervals, false, Some(&self.pointers))?;
            for _ in 0..self.delivered {
                serial.next().transpose()?;
            }
            self.serial = Some(serial);
        }
        Ok(())
    }
}
impl Iterator for Query<'_, '_> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        // Returning A needs the next match B, which in turn needs the raw
        // record after B. A third match proves that this lookahead succeeded.
        if let Err(e) = self.fill(3) {
            return Some(Err(e));
        }
        if let Some(serial) = &mut self.serial {
            return serial.next().map(|r| Ok(*r?.into_boxed_reader_record()));
        }
        let row = self.ready.pop_front()?;
        self.delivered += 1;
        Some(Ok(*row))
    }
}
impl CloseableIterator for Query<'_, '_> {
    fn hasNext(&mut self) -> bool {
        self.serial.as_ref().map_or_else(
            || !self.ready.is_empty(),
            |it| it.hasNext().unwrap_or(false),
        )
    }
    fn close(&mut self) {
        self.ready.clear();
        self.jobs = Ordered::new();
        self.submitted = self.pointers.len();
        if let Some(serial) = &mut self.serial {
            serial.close();
        }
    }
}

// Equivalence: EQH-SPARSE-BAM
pub(super) fn overlapping<'r>(
    reader: &'r mut BAMFileReader<'_>,
    path: PathBuf,
    intervals: &[QueryInterval],
) -> Result<SamReadIterator<'r>> {
    QueryInterval::assertIntervalsOptimized(intervals)
        .map_err(BAMFileReaderError::IllegalArgument)?;
    let span = BAMFileReader::getFileSpan(intervals, reader.getIndex()?)?;
    let pointers = span.and_then(|s| s.toCoordinateArray()).unwrap_or_default();
    let header = reader
        .sharedFileHeader()
        .ok_or_else(|| BAMFileReaderError::IllegalState("File reader is closed".into()))?;
    let input = Arc::new(Input {
        path,
        header,
        intervals: intervals.to_vec(),
        policy: reader.getValidationStringency(),
    });
    let mut query = Query {
        reader: Some(reader),
        input,
        pointers,
        submitted: 0,
        jobs: Ordered::new(),
        last: None,
        ready: VecDeque::new(),
        delivered: 0,
        serial: None,
    };
    // Constructor lookahead needs the first match and its successor.
    query.fill(2)?;
    Ok(SamReadIterator::new(query))
}
