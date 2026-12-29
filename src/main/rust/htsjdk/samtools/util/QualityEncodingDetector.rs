//! Identify quality encodings from raw ASCII observations. FASTQ readers
//! remain open. A SAM source supplies the quality accessors via SamQualityRecord
//! and a CloseableIterator, which is closed after its records are sampled.
#![allow(non_snake_case)]

use super::{CloseableIterator, FastqQualityFormat, IteratorError};
use crate::htsjdk::samtools::{
    fastq::{FastqReader, FastqRecord},
    SAMException,
};
use std::{
    collections::{BTreeSet, VecDeque},
    fmt,
    io::{self, BufRead},
};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FileContext {
    FASTQ,
    SAM,
}

impl FileContext {
    pub const fn values() -> [Self; 2] {
        [Self::FASTQ, Self::SAM]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::FASTQ => "FASTQ",
            Self::SAM => "SAM",
        }
    }

    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values().into_iter().find(|c| c.name()==name)
            .ok_or_else(|| format!("No enum constant htsjdk.samtools.util.QualityEncodingDetector.FileContext.{name}"))
    }
}

impl fmt::Display for FileContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// SAMRecord view used by the SAM overloads. The first accessor supplies the
/// stored ASCII quality string. Original scores from OQ are numeric Phred
/// values, or None if no original scores are available.
pub trait SamQualityRecord {
    fn getBaseQualityString(&self) -> &str;
    fn getOriginalBaseQualities(&self) -> Option<&[u8]> {
        None
    }
}

impl<T: SamQualityRecord + ?Sized> SamQualityRecord for &T {
    fn getBaseQualityString(&self) -> &str {
        T::getBaseQualityString(*self)
    }

    fn getOriginalBaseQualities(&self) -> Option<&[u8]> {
        T::getOriginalBaseQualities(*self)
    }
}

#[derive(Clone, Debug, Default)]
pub struct QualityEncodingDetector {
    // Each supported scheme has one contiguous range. The one expected
    // subrange is at the bottom of the Phred range, so extrema suffice.
    observed: Option<(i8, i8)>,
}

// The detector borrows the readers and must leave each one open at its
// next record. A failed read removes that reader from this queue only.
struct InterleavedFastqIterator<'a, R: BufRead> {
    queue: VecDeque<&'a mut FastqReader<R>>,
}

impl<R: BufRead> CloseableIterator for InterleavedFastqIterator<'_, R> {
    fn hasNext(&mut self) -> bool {
        while let Some(reader) = self.queue.front() {
            if reader.hasNext() {
                return true;
            }
            self.queue.pop_front();
        }
        false
    }

    fn close(&mut self) {}

    fn remove(&mut self) -> Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(None))
    }
}

impl<R: BufRead> Iterator for InterleavedFastqIterator<'_, R> {
    type Item = io::Result<FastqRecord>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while let Some(reader) = self.queue.pop_front() {
            if !reader.hasNext() {
                continue;
            }
            let record = reader.nextRecord();
            if record.is_ok() {
                self.queue.push_back(reader);
            }
            return Some(record);
        }
        None
    }
}

fn error(message: impl Into<String>) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        SAMException::withMessage(message),
    )
}

impl QualityEncodingDetector {
    pub const DEFAULT_MAX_RECORDS_TO_ITERATE: i64 = 10_000;

    pub const fn new() -> Self {
        Self { observed: None }
    }

    // The private Java set is queried only for emptiness and membership
    // within contiguous ranges. No individual observation escapes.
    fn getObservedAsciiQualities(&self) -> Option<(i8, i8)> {
        self.observed
    }

    fn addAsciiQuality(&mut self, qualities: impl IntoIterator<Item = u8>) {
        let (mut low, mut high) = self.observed.unwrap_or((i8::MAX, i8::MIN));
        for byte in qualities {
            let value = byte as i8;
            low = low.min(value);
            high = high.max(value);
        }
        if low <= high {
            self.observed = Some((low, high));
        }
    }

    // Phred + 33 is monotonic over valid SAM scores. Reduce the raw bytes
    // first, and leave the detector untouched if the caller must use the
    // checked SAM string conversion to report the first invalid score.
    pub(in crate::htsjdk::samtools) fn observe_valid_phred(&mut self, scores: &[u8]) -> bool {
        let mut low = u8::MAX;
        let mut high = u8::MIN;
        for &q in scores {
            low = low.min(q);
            high = high.max(q);
        }
        if high > 93 || scores.is_empty() {
            return false;
        }
        self.addAsciiQuality([low + 33, high + 33]);
        true
    }

    pub fn add(&mut self, record: &FastqRecord) -> io::Result<()> {
        let qualities = record.getBaseQualityString().ok_or_else(||
            io::Error::new(io::ErrorKind::InvalidData, "Cannot invoke \"String.getBytes()\" because the return value of \"htsjdk.samtools.fastq.FastqRecord.getBaseQualityString()\" is null")
        )?;
        self.addAsciiQuality(qualities.bytes());
        Ok(())
    }

    fn generateInterleavedFastqIterator<'a, R: BufRead>(
        readers: &'a mut [&mut FastqReader<R>],
    ) -> InterleavedFastqIterator<'a, R> {
        InterleavedFastqIterator {
            queue: readers.iter_mut().map(|reader| reader.iterator()).collect(),
        }
    }

    /// Interleave nonempty readers and leave each one at the next record.
    /// Java post-increments the count after hasNext, including the iteration
    /// at the limit when another record is still available.
    pub fn addFastqReaders<R: BufRead>(
        &mut self,
        max_records: i64,
        readers: &mut [&mut FastqReader<R>],
    ) -> io::Result<i64> {
        let mut iterator = Self::generateInterleavedFastqIterator(readers);
        let mut count = 0_i64;
        while count != max_records {
            let Some(record) = iterator.next() else {
                return Ok(count);
            };
            count = count.wrapping_add(1);
            self.add(&record?)?;
        }
        // At the limit Java still tests availability and increments the
        // count once more, without advancing any reader.
        Ok(count.wrapping_add(i64::from(iterator.hasNext())))
    }

    pub fn addSamRecord(&mut self, record: &(impl SamQualityRecord + ?Sized)) -> io::Result<()> {
        self.addSamRecordWithOriginal(record, false)
    }

    pub fn addSamRecordWithOriginal(
        &mut self,
        record: &(impl SamQualityRecord + ?Sized),
        use_original_qualities: bool,
    ) -> io::Result<()> {
        // The Java overload checks for OQ and then reads it again. A
        // stateful accessor can change its answer between those calls.
        if use_original_qualities && record.getOriginalBaseQualities().is_some() {
            let original = record.getOriginalBaseQualities().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    SAMException::nullPointer(
                        "Cannot invoke \"String.getBytes()\" because the return value of \"htsjdk.samtools.SAMUtils.phredToFastq(byte[])\" is null",
                    ),
                )
            })?;
            // Validate before committing any observations from this record.
            if let Some(&bad) = original.iter().find(|&&q| q > 93) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    SAMException::illegalArgument(format!("Cannot encode phred score: {bad}")),
                ));
            }
            self.addAsciiQuality(original.iter().map(|&q| q + 33));
            return Ok(());
        }
        self.addAsciiQuality(record.getBaseQualityString().bytes());
        Ok(())
    }

    /// The SamReader overload takes the reader's closeable iterator.
    pub fn addSam<I>(&mut self, max_records: i64, records: &mut I) -> io::Result<i64>
    where
        I: CloseableIterator + ?Sized,
        I::Item: SamQualityRecord,
    {
        self.addSamWithOriginal(max_records, records, false)
    }

    pub fn addSamWithOriginal<I>(
        &mut self,
        max_records: i64,
        records: &mut I,
        use_original_qualities: bool,
    ) -> io::Result<i64>
    where
        I: CloseableIterator + ?Sized,
        I::Item: SamQualityRecord,
    {
        let result = (|| {
            let mut count = 0_i64;
            while records.hasNext() {
                let prior = count;
                count = count.wrapping_add(1);
                if prior == max_records {
                    break;
                }
                let record = records
                    .next()
                    .ok_or_else(|| error("NoSuchElementException"))?;
                self.addSamRecordWithOriginal(&record, use_original_qualities)?;
            }
            Ok(count)
        })();
        records.close();
        result
    }

    pub fn isDeterminationAmbiguous(&self) -> io::Result<bool> {
        Ok(self.generateCandidateQualities(true)?.len() > 1)
    }

    pub fn generateCandidateQualities(
        &self,
        check_expected: bool,
    ) -> io::Result<BTreeSet<FastqQualityFormat>> {
        use FastqQualityFormat::*;
        let (low, high) = self
            .getObservedAsciiQualities()
            .ok_or_else(|| error("Cannot determine candidate qualities: no qualities found."))?;
        let mut candidates = BTreeSet::new();
        if high <= 126 {
            if low >= 33 && (!check_expected || low <= 58) {
                candidates.insert(Standard);
            }
            if low >= 59 {
                candidates.insert(Solexa);
            }
            if low >= 64 {
                candidates.insert(Illumina);
            }
        }
        Ok(candidates)
    }

    pub fn detect<R: BufRead>(
        readers: &mut [&mut FastqReader<R>],
    ) -> io::Result<FastqQualityFormat> {
        Self::detectWithLimit(Self::DEFAULT_MAX_RECORDS_TO_ITERATE, readers)
    }

    pub fn detectWithLimit<R: BufRead>(
        max_records: i64,
        readers: &mut [&mut FastqReader<R>],
    ) -> io::Result<FastqQualityFormat> {
        let mut detector = Self::new();
        detector.addFastqReaders(max_records, readers)?;
        detector.generateBestGuess(FileContext::FASTQ, None)
    }

    pub fn detectSam<I>(records: &mut I) -> io::Result<FastqQualityFormat>
    where
        I: CloseableIterator + ?Sized,
        I::Item: SamQualityRecord,
    {
        Self::detectSamWithLimit(Self::DEFAULT_MAX_RECORDS_TO_ITERATE, records)
    }

    pub fn detectSamWithLimit<I>(
        max_records: i64,
        records: &mut I,
    ) -> io::Result<FastqQualityFormat>
    where
        I: CloseableIterator + ?Sized,
        I::Item: SamQualityRecord,
    {
        Self::detectSamWithOriginal(max_records, records, false)
    }

    pub fn detectSamWithOriginal<I>(
        max_records: i64,
        records: &mut I,
        use_original_qualities: bool,
    ) -> io::Result<FastqQualityFormat>
    where
        I: CloseableIterator + ?Sized,
        I::Item: SamQualityRecord,
    {
        let mut detector = Self::new();
        detector.addSamWithOriginal(max_records, records, use_original_qualities)?;
        detector.generateBestGuess(FileContext::SAM, None)
    }

    pub fn detectSamWithExpected<I>(
        records: &mut I,
        expected: FastqQualityFormat,
    ) -> io::Result<FastqQualityFormat>
    where
        I: CloseableIterator + ?Sized,
        I::Item: SamQualityRecord,
    {
        let mut detector = Self::new();
        detector.addSam(Self::DEFAULT_MAX_RECORDS_TO_ITERATE, records)?;
        detector.generateBestGuess(FileContext::SAM, Some(expected))
    }

    pub fn generateBestGuess(
        &self,
        context: FileContext,
        expected: Option<FastqQualityFormat>,
    ) -> io::Result<FastqQualityFormat> {
        use FastqQualityFormat::*;
        let possible = self.generateCandidateQualities(expected.is_none())?;
        if let Some(expected) = expected {
            return if possible.contains(&expected) {
                Ok(expected)
            } else {
                Err(error(format!("The quality values do not fall in the range appropriate for the expected quality of {expected}.")))
            };
        }
        match possible.len() {
            0 => Err(error(
                "The quality format cannot be determined: all formats were excluded.",
            )),
            1 => Ok(*possible.first().expect("one candidate")),
            2 if !possible.contains(&Standard) => Ok(Illumina),
            2 if possible.contains(&Illumina) => Ok(match context {
                FileContext::FASTQ => Illumina,
                FileContext::SAM => Standard,
            }),
            2 => Ok(Standard),
            3 => Err(error(
                "The quality format cannot be determined: no formats were excluded.",
            )),
            _ => Err(error("Unreachable code.")),
        }
    }
}
