/*
 * The MIT License
 *
 * Copyright (c) 2009-2016 The Broad Institute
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

//! Single-pass SAM and BAM validation. A validator consumes one reader and
//! keeps its diagnostic counts after the report is written. Reference sources
//! and readers belong to the caller. Coordinate-sorted input uses disk-backed
//! mate partitions, while other sort orders retain pending mates in memory.
#![allow(non_snake_case)]

use super::{
    coordinate_sorted_pair_info_map::{ordered, Ordered},
    cram::io::CRAMByteReader,
    metrics::{MetricBase, MetricsFile},
    reference::{ReferenceSequenceFile, ReferenceSequenceFileWalker},
    util::{
        input_warnings, BlockCompressedInputStream, FastqQualityFormat, FileContext,
        FileTermination, Histogram, HistogramKey, Log, ProgressLogger, QualityEncodingDetector,
        SamQualityRecord, SequenceUtil, SequenceUtilError,
    },
    BamIndexValidator, CoordinateSortedPairInfoMap, GenomicIndexUtil, IndexValidationStringency,
    PairInfoCodec, PairInfoMapError, PairInfoOrder, PlatformValue, SAMAttributeError, SAMException,
    SAMFileHeader, SAMRecord, SAMRecordError, SAMSequenceDictionary, SAMTag, SAMTagValue, SAMUtils,
    SAMUtilsError, SAMValidationError as Diagnostic, SAMValidationErrorSeverity as Severity,
    SAMValidationErrorType as Kind, SamInputResource, SamReader, SamReaderError, SortOrder,
    ValidationStringency,
};
#[path = "ValidationBatch.rs"]
mod validation_batch;
use crate::throwable::is_error;
use java_behavior::hash_map::JavaHashMap;
use std::{
    collections::HashSet,
    fmt,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use validation_batch::{Batches, Checked, Nm, Row};

#[derive(Debug)]
pub enum SamFileValidationFailure {
    MaxOutputExceeded,
    Sam(SAMException),
    Format(String, Box<Self>),
    Reader(Box<SamReaderError>),
    Record(SAMRecordError),
    Attribute(SAMAttributeError),
    Utils(Box<SAMUtilsError>),
    Sequence(Box<SequenceUtilError>),
    Pairs(PairInfoMapError),
    Io(io::Error),
}
use SamFileValidationFailure as Failure;
type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    pub fn className(&self) -> &'static str {
        match self {
            Self::MaxOutputExceeded => {
                "htsjdk.samtools.SamFileValidator$MaxOutputExceededException"
            }
            Self::Sam(_) | Self::Format(..) => "htsjdk.samtools.SAMException",
            Self::Reader(e) => e.className(),
            Self::Record(e) => e.className(),
            Self::Attribute(e) => e.className(),
            Self::Utils(e) => e.className(),
            Self::Sequence(e) => e.className(),
            Self::Pairs(e) => e.className(),
            Self::Io(_) => "java.io.IOException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::MaxOutputExceeded => Some("maxVerboseOutput exceeded.".to_owned()),
            Self::Sam(e) => e.getMessage().map(str::to_owned),
            Self::Format(s, _) => Some(s.clone()),
            Self::Reader(e) => e.getMessage(),
            Self::Record(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Attribute(e) => e.getMessageOrNull().map(str::to_owned),
            Self::Utils(e) => Some(e.getMessage()),
            Self::Sequence(e) => Some(e.getMessage()),
            Self::Pairs(e) => e.getMessage().map(str::to_owned),
            Self::Io(e) => Some(e.to_string()),
        }
    }
    fn sam(message: impl Into<String>) -> Self {
        Self::Sam(SAMException::withMessage(message))
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().as_deref().unwrap_or(self.className()))
    }
}
impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::MaxOutputExceeded => None,
            Self::Sam(e) => Some(e),
            Self::Format(_, e) => Some(e.as_ref()),
            Self::Reader(e) => Some(e.as_ref()),
            Self::Record(e) => Some(e),
            Self::Attribute(e) => Some(e),
            Self::Utils(e) => Some(e.as_ref()),
            Self::Sequence(e) => Some(e.as_ref()),
            Self::Pairs(e) => Some(e),
            Self::Io(e) => Some(e),
        }
    }
}
macro_rules! convert {
    ($($ty:ty => $variant:ident),+ $(,)?) => {
        $(impl From<$ty> for Failure{
            fn from(error:$ty)->Self{Self::$variant(error.into())}
        })+
    }
}
convert!(SAMException=>Sam, SamReaderError=>Reader, SAMRecordError=>Record,
    SAMAttributeError=>Attribute,SAMUtilsError=>Utils,SequenceUtilError=>Sequence,
    PairInfoMapError=>Pairs,io::Error=>Io);

impl HistogramKey for Kind {
    fn histogramCompare(&self, other: &Self) -> i32 {
        self.ordinal() - other.ordinal()
    }
    fn histogramHashCode(&self) -> i32 {
        self.ordinal()
    }
    fn histogramText(&self) -> String {
        self.to_string()
    }
}

/// The empty metrics class used by the summary histogram.
pub struct ValidationMetrics(MetricBase);
impl ValidationMetrics {
    pub fn new() -> Self {
        Self(MetricBase::withFields(
            "htsjdk.samtools.SamFileValidator$ValidationMetrics",
            [],
        ))
    }
}
impl Default for ValidationMetrics {
    fn default() -> Self {
        Self::new()
    }
}
impl std::ops::Deref for ValidationMetrics {
    type Target = MetricBase;
    fn deref(&self) -> &MetricBase {
        &self.0
    }
}

/// Optional host services for a validation pass. Text overrides apply only to diagnostics that are actually emitted.
pub trait SamValidationHooks {
    /// Use `()` for the built-in Java map order.
    type Order: PairInfoOrder<String>;
    /// Supply a fresh traversal order per mate map.
    fn pairOrder(&mut self) -> Self::Order;
    /// Opt into read-ahead on regular BAM files. The progress hook must
    /// have no effect: checked frames need no SAMRecord on the reader.
    fn allow_batches(&self) -> bool {
        false
    }
    fn startRecords(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn progress(&mut self, _record: &SAMRecord) -> io::Result<()> {
        Ok(())
    }
    fn versionList(&mut self) -> io::Result<String> {
        Ok(SAMFileHeader::ACCEPTABLE_VERSIONS.join(", "))
    }
    fn attributeText(&mut self, _value: &SAMTagValue) -> io::Result<Option<String>> {
        Ok(None)
    }
}
impl SamValidationHooks for () {
    type Order = ();
    fn pairOrder(&mut self) {}
    fn allow_batches(&self) -> bool {
        true
    }
}

pub struct SamFileValidator<W, H = ()> {
    hooks: H,
    out: W,
    max_temp_files: i32,
    histogram: Option<Histogram<Kind>>,
    ignored: HashSet<Kind>,
    ignore_warnings: bool,
    skip_mates: bool,
    bisulfite: bool,
    verbose: bool,
    limit: i32,
    index: IndexValidationStringency,
    warnings: i32,
    errors: i32,
    missing_dictionary: bool,
    quality_count: i32,
}
impl<W: Write> SamFileValidator<W> {
    pub fn new(out: W, maxTempFiles: i32) -> Self {
        Self::newWithHooks(out, maxTempFiles, ())
    }
}
impl<W: Write, H: SamValidationHooks> SamFileValidator<W, H> {
    pub const MAX_QUALITY_NOT_STORED_ERRORS: i32 = 100;
    pub fn newWithHooks(out: W, maxTempFiles: i32, hooks: H) -> Self {
        Self {
            hooks,
            out,
            max_temp_files: maxTempFiles,
            histogram: Some(Histogram::new()),
            ignored: HashSet::new(),
            ignore_warnings: false,
            skip_mates: false,
            bisulfite: false,
            verbose: false,
            limit: 100,
            index: IndexValidationStringency::NONE,
            warnings: 0,
            errors: 0,
            missing_dictionary: false,
            quality_count: 0,
        }
    }
    pub fn intoInner(self) -> W {
        self.out
    }
    pub fn getErrorsByType(&self) -> Option<&Histogram<Kind>> {
        self.histogram.as_ref()
    }
    pub fn setErrorsToIgnore(&mut self, types: impl IntoIterator<Item = Kind>) {
        let set: HashSet<_> = types.into_iter().collect();
        if !set.is_empty() {
            self.ignored = set;
        }
    }
    pub fn setIgnoreWarnings(&mut self, ignore: bool) {
        self.ignore_warnings = ignore;
    }
    pub fn setSkipMateValidation(&mut self, skip: bool) {
        self.skip_mates = skip;
    }
    pub fn getSkipMateValidation(&self) -> bool {
        self.skip_mates
    }
    pub fn setVerbose(&mut self, verbose: bool, maxVerboseOutput: i32) {
        self.verbose = verbose;
        self.limit = maxVerboseOutput;
    }
    pub fn getNumWarnings(&self) -> i32 {
        self.warnings
    }
    pub fn getNumErrors(&self) -> i32 {
        self.errors
    }
    pub fn isBisulfiteSequenced(&self) -> bool {
        self.bisulfite
    }
    pub fn setBisulfiteSequenced(&mut self, bisulfiteSequenced: bool) {
        self.bisulfite = bisulfiteSequenced;
    }
    pub fn setValidateIndex(&mut self, validate: bool) -> &mut Self {
        self.setIndexValidationStringency(if validate {
            IndexValidationStringency::EXHAUSTIVE
        } else {
            IndexValidationStringency::NONE
        })
    }
    pub fn setIndexValidationStringency(
        &mut self,
        stringency: IndexValidationStringency,
    ) -> &mut Self {
        self.index = stringency;
        self
    }

    fn add(&mut self, diagnostic: Diagnostic) -> Result<()> {
        let kind = diagnostic.getType();
        if self.ignored.contains(&kind) {
            return Ok(());
        }
        match kind.severity() {
            Severity::WARNING if self.ignore_warnings => return Ok(()),
            Severity::WARNING => self.warnings = self.warnings.wrapping_add(1),
            Severity::ERROR => self.errors = self.errors.wrapping_add(1),
        }
        let histogram = self.histogram.as_mut().ok_or_else(finished)?;
        histogram.increment(kind);
        if self.verbose {
            writeln!(self.out, "{diagnostic}")?;
            self.out.flush()?;
            if histogram.getCount() >= f64::from(self.limit) {
                return Err(Failure::MaxOutputExceeded);
            }
        }
        Ok(())
    }
    fn report(&mut self, kind: Kind, message: &str) -> Result<()> {
        self.add(Diagnostic::new(kind, Some(message), None))
    }
    pub fn validateBamFileTermination(&mut self, inputFile: impl AsRef<Path>) -> Result<()> {
        let path = inputFile.as_ref();
        let read_state = || -> io::Result<Option<FileTermination>> {
            let mut prefix = Vec::with_capacity(18);
            File::open(path)?.take(18).read_to_end(&mut prefix)?;
            if !BlockCompressedInputStream::isValidFile(&mut CRAMByteReader::new(prefix))? {
                return Ok(None);
            }
            BlockCompressedInputStream::checkTermination(path).map(Some)
        };
        let state =
            read_state().map_err(|e| SAMException::withMessageAndCause("IOException", e))?;
        let (kind, message) = match state {
            Some(FileTermination::DEFECTIVE) => (
                Kind::TRUNCATED_FILE,
                "BAM file has defective last gzip block",
            ),
            Some(FileTermination::HAS_HEALTHY_LAST_BLOCK) => (
                Kind::BAM_FILE_MISSING_TERMINATOR_BLOCK,
                "Older BAM file -- does not have terminator block",
            ),
            _ => return Ok(()),
        };
        input_warnings::silence(path);
        let uri = SamInputResource::ofPath(path)
            .data()
            .asUrl()
            .map(|url| url.replacen("file:", "file://", 1));
        self.add(Diagnostic::new(kind, Some(message), uri.as_deref()))
    }
    pub fn validateSamFileSummary<'a>(
        &mut self,
        reader: &mut (impl SamReader<'a> + ?Sized),
        reference: Option<&mut dyn ReferenceSequenceFile>,
    ) -> Result<bool> {
        self.run(reader, reference)?;
        let histogram = self.histogram.as_mut().ok_or_else(finished)?;
        let result = histogram.isEmpty();
        if histogram.getCount() > 0.0 {
            let mut summary = Histogram::withLabels("Error Type", "Count");
            for bin in histogram.values() {
                summary.incrementBy(bin.getId().getHistogramString(), bin.getValue());
            }
            let mut file = MetricsFile::<String>::new();
            histogram.setBinLabel("Error Type");
            histogram.setValueLabel("Count");
            file.setHistogram(summary);
            file.write(&mut self.out)?;
        }
        self.histogram = None;
        Ok(result)
    }
    pub fn validateSamFileVerbose<'a>(
        &mut self,
        reader: &mut (impl SamReader<'a> + ?Sized),
        reference: Option<&mut dyn ReferenceSequenceFile>,
    ) -> Result<bool> {
        match self.run(reader, reference) {
            Err(Failure::MaxOutputExceeded) => writeln!(
                self.out,
                "Maximum output of [{}] errors reached.",
                self.limit
            )?,
            result => result?,
        }
        Ok(self.histogram.take().ok_or_else(finished)?.isEmpty())
    }
    fn run<'a>(
        &mut self,
        reader: &mut (impl SamReader<'a> + ?Sized),
        reference: Option<&mut dyn ReferenceSequenceFile>,
    ) -> Result<()> {
        let result = self.validate(reader, reference);
        let flush = self.out.flush();
        result?;
        Ok(flush?)
    }
    fn validate<'a>(
        &mut self,
        reader: &mut (impl SamReader<'a> + ?Sized),
        reference: Option<&mut dyn ReferenceSequenceFile>,
    ) -> Result<()> {
        let header = reader
            .getFileHeader()
            .ok_or_else(|| Failure::sam("Missing SAM file header"))?;
        let order = header.getSortOrder();
        let mut pairs = if order == SortOrder::coordinate {
            Pairs::Disk(Box::new(CoordinateSortedPairInfoMap::newWithOrder(
                self.max_temp_files,
                Codec,
                self.hooks.pairOrder(),
            )?))
        } else {
            Pairs::Memory(JavaHashMap::new(), self.hooks.pairOrder())
        };
        let mut walker = reference.map(ReferenceSequenceFileWalker::new);
        let dictionary = match &walker {
            Some(walker) => walker.getSequenceDictionary()?,
            None => None,
        };
        let groups = self.validate_header(header, dictionary)?;
        {
            let mut iter = reader.iterator()?;
            self.hooks.startRecords()?;
            let log = Log::getInstance("SamFileValidator");
            let mut progress = ProgressLogger::withVerb(log, 10_000_000, "Validated Read")
                .expect("positive frequency")
                .withoutLog();
            let result = self.records(
                &mut iter,
                &mut progress,
                &mut pairs,
                walker.as_mut(),
                order,
                &groups,
            );
            iter.close();
            if let Err(error) = result {
                match error.className() {
                    "htsjdk.samtools.SAMFormatException" => {
                        // The original expression appends the digit 1 after the count.
                        let count = progress.getCount();
                        let message = format!("SAMFormatException on record {count}1");
                        writeln!(self.out, "{message}")?;
                        return Err(Failure::Format(message, Box::new(error)));
                    }
                    "htsjdk.samtools.FileTruncatedException" => {
                        self.report(Kind::TRUNCATED_FILE, "File is truncated")?
                    }
                    _ => return Err(error),
                }
            }
        }
        self.unmatched(pairs)?;
        let index = match self.index {
            IndexValidationStringency::NONE => Ok(0),
            IndexValidationStringency::EXHAUSTIVE => {
                BamIndexValidator::exhaustivelyTestIndex(reader)
            }
            IndexValidationStringency::LESS_EXHAUSTIVE => {
                BamIndexValidator::lessExhaustivelyTestIndex(reader)
            }
        };
        if let Err(error) = index {
            if is_error(error.className()) {
                return Err(error.into());
            }
            self.add(Diagnostic::new(
                Kind::INVALID_INDEX_FILE_POINTER,
                error.getMessage().as_deref(),
                None,
            ))?;
        }
        if self.histogram.as_ref().ok_or_else(finished)?.isEmpty() {
            writeln!(self.out, "No errors found")?;
        }
        Ok(())
    }
    fn validate_header(
        &mut self,
        header: &SAMFileHeader,
        reference: Option<&SAMSequenceDictionary>,
    ) -> Result<HashSet<String>> {
        for error in header.getValidationErrors() {
            self.add(error.clone())?;
        }
        match header.getVersion() {
            None => self.report(Kind::MISSING_VERSION_NUMBER, "Header has no version number")?,
            Some(version) if !SAMFileHeader::ACCEPTABLE_VERSIONS.contains(&version) => {
                let versions =
                    if self.verbose && !self.ignored.contains(&Kind::INVALID_VERSION_NUMBER) {
                        self.hooks.versionList()?
                    } else {
                        String::new()
                    };
                self.report(Kind::INVALID_VERSION_NUMBER,&format!("Header version: {version} does not match any of the acceptable versions: {versions}"))?;
            }
            _ => {}
        }
        let dictionary = header.getSequenceDictionary();
        if dictionary.isEmpty() {
            self.missing_dictionary = true;
        } else {
            if reference.is_some()
                && !dictionary
                    .isSameDictionary(reference)
                    .map_err(Failure::sam)?
            {
                self.report(
                    Kind::MISMATCH_FILE_SEQ_DICT,
                    "Mismatch between file and sequence dictionary",
                )?;
            }
            let long: Vec<_> = dictionary
                .getSequences()
                .iter()
                .filter(|s| s.getSequenceLength() > GenomicIndexUtil::BIN_GENOMIC_SPAN)
                .map(ToString::to_string)
                .collect();
            if !long.is_empty() {
                self.report(
                    Kind::REF_SEQ_TOO_LONG_FOR_BAI,
                    &format!(
                        "Reference sequences are too long for BAI indexing: {}",
                        long.join(", ")
                    ),
                )?;
            }
        }
        if header.getReadGroups().is_empty() {
            self.report(Kind::MISSING_READ_GROUP, "Read groups is empty")?;
        }
        let programs = header.getProgramRecords();
        for (i, program) in programs.iter().enumerate() {
            let id = program.getProgramGroupId();
            for other in &programs[i + 1..] {
                if id == other.getProgramGroupId() {
                    self.report(
                        Kind::DUPLICATE_PROGRAM_GROUP_ID,
                        &format!("Duplicate program group id: {}", id.unwrap_or("null")),
                    )?;
                }
            }
        }
        let mut groups = HashSet::new();
        for group in header.getReadGroups() {
            let id = group.getReadGroupId();
            let name = id.unwrap_or("null");
            if !groups.insert(name.to_owned()) {
                self.report(
                    Kind::DUPLICATE_READ_GROUP_ID,
                    &format!("Duplicate read group id: {name}"),
                )?;
            }
            match group.getPlatform(){
                None|Some("")=>self.add(Diagnostic::new(Kind::MISSING_PLATFORM_VALUE,Some("A platform (PL) attribute was not found for read group "),id))?,
                Some(value) if PlatformValue::valueOf(&value.to_uppercase()).is_err()=>self.add(Diagnostic::new(Kind::INVALID_PLATFORM_VALUE,Some(&format!("The platform (PL) attribute ({value}) + was not one of the valid values for read group ")),id))?,
                _=>{}
            }
        }
        Ok(groups)
    }
    // Equivalence: EQH-VALIDATION-BATCHES
    fn records(
        &mut self,
        iter: &mut super::SamReadIterator<'_>,
        progress: &mut ProgressLogger,
        pairs: &mut Pairs<impl PairInfoOrder<String>>,
        mut walker: Option<&mut ReferenceSequenceFileWalker<'_>>,
        order: SortOrder,
        groups: &HashSet<String>,
    ) -> Result<()> {
        let mut detector = QualityEncodingDetector::new();
        let comparator = order.getComparatorInstance();
        let mut previous: Option<SAMRecord> = None;
        let mut batches = if self.hooks.allow_batches()
            && !self.missing_dictionary
            && order != SortOrder::duplicate
        {
            iter.start_validation()
                .map(|h| Batches::new(h, self.bisulfite))
        } else {
            None
        };
        let mut position = None;
        loop {
            let mut record = if let Some(stream) = &mut batches {
                let Some(next) = stream.next(iter, walker.as_deref()) else {
                    break;
                };
                match next? {
                    Row::Full(record) => *record,
                    Row::Checked(name, checked, chrom) => {
                        detector.observe_valid_phred(&checked.qualities);
                        let number = progress.getCount().wrapping_add(1);
                        if checked.flags & 1 != 0 && !self.skip_mates {
                            self.match_mate(name.to_owned(), checked.index, pairs, || {
                                Ok(checked.pair(number))
                            })?;
                        }
                        let sorted = self.check_position(
                            order,
                            &mut position,
                            name,
                            (checked.index, checked.start),
                            number,
                        )?;
                        let nm = self.report_nm(&checked.nm, Some(name), number);
                        Self::check_nm_result(nm, sorted)?;
                        self.quality_count = self.quality_count.wrapping_add(1);
                        progress.recordNamed(chrom, checked.start, Some(name));
                        continue;
                    }
                }
            } else {
                let Some(result) = iter.next() else { break };
                result?
            };
            let quality_missing = match record.tryGetBaseQualities()? {
                // One actual Phred 9 also encodes as "*" in the Java check.
                Some(scores) if detector.observe_valid_phred(scores) => scores == [b'*' - 33],
                _ => {
                    let text = record.getBaseQualityString()?.unwrap_or_default();
                    detector.addSamRecord(&Quality(&text))?;
                    text == "*"
                }
            };
            let number = progress.getCount().wrapping_add(1);
            if let Some(errors) = record.isValid()? {
                for mut error in errors {
                    error.setRecordNumber(number);
                    self.add(error)?;
                }
            }
            if record.getReadPairedFlag() && !record.isSecondaryOrSupplementary() {
                self.cigar(&mut record, number, false)?;
                if !self.skip_mates {
                    self.mates(&record, number, pairs)?;
                }
            }
            let mut sorted = true;
            let name = record.tryGetReadName()?;
            if batches.is_some() {
                sorted = self.check_position(
                    order,
                    &mut position,
                    name.unwrap_or_default(),
                    (record.getReferenceIndex()?, record.getAlignmentStart()),
                    number,
                )?;
            } else if let (Some(cmp), Some(prev)) = (&comparator, &previous) {
                sorted = cmp.fileOrderCompare(prev, &record)? <= 0;
                if !sorted {
                    self.add(Diagnostic::withRecordNumber(Kind::RECORD_OUT_OF_ORDER,Some(&format!(
                        "The record is out of [{order}] order, prior read name [{}], prior coodinates [{}:{}]",
                        prev.tryGetReadName()?.unwrap_or("null"),prev.getReferenceIndex()?,prev.getAlignmentStart())),name,number))?;
                }
            }
            match record.getReadGroup()? {
                None => self.add(Diagnostic::new(
                    Kind::RECORD_MISSING_READ_GROUP,
                    Some("A record is missing a read group"),
                    name,
                ))?,
                Some(rg) if !groups.contains(rg.getId().unwrap_or("null")) => {
                    self.add(Diagnostic::new(
                        Kind::READ_GROUP_NOT_FOUND,
                        Some("A record has a read group not found in the header: "),
                        Some(&format!(
                            "{}, {}",
                            name.unwrap_or("null"),
                            rg.getReadGroupId().unwrap_or("null")
                        )),
                    ))?
                }
                _ => {}
            }
            if !record.getReadUnmappedFlag() && self.cigar(&mut record, number, true)? {
                let result = self.nm(&record, number, walker.as_deref_mut());
                Self::check_nm_result(result, sorted)?;
            }
            self.secondary(&record, number)?;
            self.tags(&record, number)?;
            if self.missing_dictionary && !record.getReadUnmappedFlag() {
                self.report(
                    Kind::MISSING_SEQUENCE_DICTIONARY,
                    "Sequence dictionary is empty",
                )?;
                self.missing_dictionary = false;
            }
            // The counter advances for every record, including records with stored qualities.
            let count = self.quality_count;
            self.quality_count = self.quality_count.wrapping_add(1);
            if count < Self::MAX_QUALITY_NOT_STORED_ERRORS && quality_missing {
                self.add(Diagnostic::withRecordNumber(Kind::QUALITY_NOT_STORED,Some("QUAL field is set to * (unspecified quality scores), this is allowed by the SAM specification but many tools expect reads to include qualities "),record.tryGetReadName()?,number))?;
            }
            // `name` above is this record's, so it can be read.
            progress.recordReadable(&record);
            self.hooks.progress(&record)?;
            if batches.is_none() && comparator.is_some() {
                previous = Some(record);
            }
        }
        if progress.getCount() > 0 {
            match detector.generateBestGuess(FileContext::SAM, Some(FastqQualityFormat::Standard)) {
                Ok(FastqQualityFormat::Standard) => {}
                Ok(format) => self.report(
                    Kind::INVALID_QUALITY_FORMAT,
                    &format!("Detected {format} quality score encoding, but expected Standard."),
                )?,
                Err(error) => self.report(Kind::INVALID_QUALITY_FORMAT, &error.to_string())?,
            }
        }
        Ok(())
    }
    fn cigar(&mut self, record: &mut SAMRecord, number: i64, read: bool) -> Result<bool> {
        let saved = record.getValidationStringency();
        record.setValidationStringency(ValidationStringency::LENIENT);
        let result = if read {
            record.validateCigar(number).map_err(Failure::from)
        } else {
            SAMUtils::validateMateCigar(record, number).map_err(Failure::from)
        };
        record.setValidationStringency(saved);
        let errors = result?.unwrap_or_default();
        let valid = errors.is_empty();
        for error in errors {
            self.add(error)?;
        }
        Ok(valid)
    }
    fn check_nm_result(result: Result<()>, sorted: bool) -> Result<()> {
        if let Err(e) = result {
            // The Java catch covers SAMException from the walker or
            // mismatch calculation, and its output-limit subclass.
            // A tag coercion error is still a plain RuntimeException.
            let sam_exception = match &e {
                Failure::Sam(_) | Failure::MaxOutputExceeded => true,
                Failure::Sequence(cause) => {
                    matches!(cause.as_ref(), SequenceUtilError::Sam(_))
                }
                _ => false,
            };
            if sorted || !sam_exception {
                return Err(e);
            }
        }
        Ok(())
    }

    // Equivalence: EQH-VALIDATION-BATCHES
    fn check_position(
        &mut self,
        order: SortOrder,
        previous: &mut Option<Position>,
        name: &str,
        current: (i32, i32),
        number: i64,
    ) -> Result<bool> {
        let mut sorted = true;
        if let Some(prev) = previous {
            sorted = match order {
                SortOrder::coordinate => {
                    super::SAMRecordCoordinateComparator::compare_positions(prev.at, current) <= 0
                }
                SortOrder::queryname => {
                    super::SAMRecordQueryNameComparator::compareReadNames(&prev.name, name) <= 0
                }
                _ => return Ok(true),
            };
            if !sorted {
                self.add(Diagnostic::withRecordNumber(Kind::RECORD_OUT_OF_ORDER,Some(&format!(
                    "The record is out of [{order}] order, prior read name [{}], prior coodinates [{}:{}]",
                    prev.name,prev.at.0,prev.at.1)),Some(name),number))?;
            }
            name.clone_into(&mut prev.name);
            prev.at = current;
        } else if matches!(order, SortOrder::coordinate | SortOrder::queryname) {
            *previous = Some(Position {
                name: name.to_owned(),
                at: current,
            });
        }
        Ok(sorted)
    }

    fn report_nm(&mut self, nm: &Nm, name: Option<&str>, number: i64) -> Result<()> {
        match nm {
            Nm::Valid => Ok(()),
            Nm::Missing => self.add(Diagnostic::withRecordNumber(
                Kind::MISSING_TAG_NM,
                Some("NM tag (nucleotide differences) is missing"),
                name,
                number,
            )),
            Nm::Mismatch(stored, actual) => {
                let message = format!(
                    "NM tag (nucleotide differences) in file [{stored}] does not match reality [{actual}]"
                );
                self.add(Diagnostic::withRecordNumber(
                    Kind::INVALID_TAG_NM,
                    Some(&message),
                    name,
                    number,
                ))
            }
        }
    }
    fn nm(
        &mut self,
        record: &SAMRecord,
        number: i64,
        walker: Option<&mut ReferenceSequenceFileWalker<'_>>,
    ) -> Result<()> {
        let Some(stored) = record.getIntegerAttribute(SAMTag::NM)? else {
            return self.report_nm(&Nm::Missing, record.tryGetReadName()?, number);
        };
        if let Some(walker) = walker {
            let sequence = walker.get(record.getReferenceIndex()?)?;
            let actual = SequenceUtil::calculateSamNmTagWithOptions(
                record,
                sequence.getBases(),
                0,
                self.bisulfite,
            )?;
            if stored != actual {
                self.report_nm(
                    &Nm::Mismatch(stored, actual),
                    record.tryGetReadName()?,
                    number,
                )?;
            }
        }
        Ok(())
    }
    fn secondary(&mut self, record: &SAMRecord, number: i64) -> Result<()> {
        let name = record.tryGetReadName()?;
        let length = record.getReadLength();
        if let Some(e2) = string_tag(record, SAMTag::E2)? {
            let len = e2.encode_utf16().count() as i32;
            if len != length {
                self.add(Diagnostic::withRecordNumber(
                    Kind::MISMATCH_READ_LENGTH_AND_E2_LENGTH,
                    Some(&format!("E2 tag length ({len}) != read length ({length})")),
                    name,
                    number,
                ))?;
            }
            for (&primary, secondary) in record
                .tryGetReadBases()?
                .unwrap_or_default()
                .iter()
                .zip(e2.encode_utf16().map(|v| v as u8))
            {
                if !SequenceUtil::isNoCall(primary)
                    && !SequenceUtil::isNoCall(secondary)
                    && SequenceUtil::basesEqual(primary, secondary)
                {
                    self.add(Diagnostic::withRecordNumber(
                        Kind::E2_BASE_EQUALS_PRIMARY_BASE,
                        Some(&format!(
                            "Secondary base call  ({}) == primary base call ({})",
                            char::from(secondary),
                            char::from(primary)
                        )),
                        name,
                        number,
                    ))?;
                    break;
                }
            }
        }
        if let Some(u2) = string_tag(record, SAMTag::U2)? {
            let len = u2.encode_utf16().count() as i32;
            if len != length {
                self.add(Diagnostic::withRecordNumber(
                    Kind::MISMATCH_READ_LENGTH_AND_U2_LENGTH,
                    Some(&format!("U2 tag length ({len}) != read length ({length})")),
                    name,
                    number,
                ))?;
            }
        }
        Ok(())
    }
    fn tags(&mut self, record: &SAMRecord, number: i64) -> Result<()> {
        let name = record.tryGetReadName()?;
        // A strictly increasing list of valid binary keys has no duplicates.
        // Avoid allocating a tag vector, cloning every value and building a
        // set on the normal path. Keep the full checked conversion before
        // any diagnostic on unusual input, including invalid tag numbers.
        let mut last = -1;
        let mut ordinary = true;
        if let Some(head) = record.tryGetBinaryAttributes()? {
            for node in head.iter() {
                let key = node.tag();
                if key <= last
                    || key == i16::MAX
                    || key == SAMTag::CG.getBinaryTag()
                    || matches!(node.value(), SAMTagValue::Long(_))
                {
                    ordinary = false;
                    break;
                }
                last = key;
            }
        }
        if ordinary {
            return Ok(());
        }
        let attributes = record.getAttributes()?;
        let mut tags = HashSet::with_capacity(attributes.len());
        for attribute in &attributes {
            let tag = &attribute.tag;
            if matches!(attribute.value, SAMTagValue::Long(_)) {
                self.add(Diagnostic::withRecordNumber(
                    Kind::TAG_VALUE_TOO_LARGE,
                    Some(&format!("Numeric value too large for tag {tag}")),
                    name,
                    number,
                ))?;
            }
            if !tags.insert(tag.as_str()) {
                self.add(Diagnostic::withRecordNumber(
                    Kind::DUPLICATE_SAM_TAG,
                    Some(&format!("Duplicate SAM tag ({tag}) found.")),
                    name,
                    number,
                ))?;
            }
        }
        if tags.contains("CG") {
            let value = self.cg_text(record)?;
            self.add(Diagnostic::withRecordNumber(Kind::CG_TAG_FOUND_IN_ATTRIBUTES,Some(&format!("The CG Tag should only be used in BAM format to hold a large cigar. It was found containing the value: {value}")),name,number))?;
        }
        Ok(())
    }
    fn cg_text(&mut self, record: &SAMRecord) -> Result<String> {
        if !self.verbose || self.ignored.contains(&Kind::CG_TAG_FOUND_IN_ATTRIBUTES) {
            return Ok(String::new());
        }
        let cg = record.getAttribute(SAMTag::CG)?;
        if let Some(value) = cg {
            if let Some(text) = self.hooks.attributeText(value)? {
                return Ok(text);
            }
        }
        Ok(match cg {
            None => "null".to_owned(),
            // Native arrays have no JVM identity hash. Use their content hash
            // for the otherwise opaque suffix of the diagnostic.
            Some(v) if v.className().starts_with('[') => {
                format!("{}@{:x}", v.className(), v.hashCode() as u32)
            }
            Some(v) => super::TextTagCodec::new()
                .encode("CG", v)
                .map_err(Failure::sam)?
                .chars()
                .skip(5)
                .collect(),
        })
    }
    fn mates(
        &mut self,
        record: &SAMRecord,
        number: i64,
        pairs: &mut Pairs<impl PairInfoOrder<String>>,
    ) -> Result<()> {
        let name = record.tryGetReadName()?.unwrap_or_default().to_owned();
        let index = record.getReferenceIndex()?;
        self.match_mate(name, index, pairs, || PairEndInfo::new(record, number))
    }

    fn match_mate(
        &mut self,
        name: String,
        index: i32,
        pairs: &mut Pairs<impl PairInfoOrder<String>>,
        build: impl FnOnce() -> Result<PairEndInfo>,
    ) -> Result<()> {
        let prior = match pairs {
            Pairs::Memory(map, order) => {
                order.update(&name, false)?;
                map.remove(&name)
            }
            Pairs::Disk(map) => map.remove(index, &name)?,
        };
        let current = build()?;
        if let Some(first) = prior {
            self.validate_pair(&name, &first, &current)?;
        } else {
            match pairs {
                Pairs::Memory(map, order) => {
                    order.update(&name, true)?;
                    map.put(name, current);
                }
                Pairs::Disk(map) => map.put(current.mate.index, name, current)?,
            }
        }
        Ok(())
    }
    fn unmatched(&mut self, pairs: Pairs<impl PairInfoOrder<String>>) -> Result<()> {
        match pairs {
            Pairs::Memory(map, order) => self.report_unmatched(map, order),
            Pairs::Disk(mut disk) => {
                // A bad mate reference can place two ends into different partitions.
                let mut pending = JavaHashMap::new();
                let mut order = self.hooks.pairOrder();
                let mut iter = disk.iterator()?;
                for item in &mut iter {
                    let (name, end) = item?;
                    order.update(&name, false)?;
                    if let Some(prior) = pending.remove(&name) {
                        self.validate_pair(&name, &prior, &end)?;
                    } else {
                        order.update(&name, true)?;
                        pending.put(name, end);
                    }
                }
                iter.close();
                self.report_unmatched(pending, order)
            }
        }
    }
    fn report_unmatched(
        &mut self,
        mut unmatched: JavaHashMap<String, PairEndInfo>,
        mut order: impl PairInfoOrder<String>,
    ) -> Result<()> {
        visit_unmatched(&mut unmatched, &mut order, |it| {
            while it.hasNext() {
                let (name, _) = it.next()?;
                self.add(Diagnostic::new(
                    Kind::MATE_NOT_FOUND,
                    Some("Mate not found for paired read"),
                    Some(name),
                ))?;
            }
            Ok(())
        })
    }
    fn validate_pair(
        &mut self,
        name: &str,
        first: &PairEndInfo,
        second: &PairEndInfo,
    ) -> Result<()> {
        for (left, right) in [(first, second), (second, first)] {
            let a = &left.mate;
            let b = &right.read;
            for (mismatch, kind, message) in [
                (
                    a.start != b.start,
                    Kind::MISMATCH_MATE_ALIGNMENT_START,
                    "Mate alignment does not match alignment start of mate",
                ),
                (
                    a.reverse != b.reverse,
                    Kind::MISMATCH_FLAG_MATE_NEG_STRAND,
                    "Mate negative strand flag does not match read negative strand flag of mate",
                ),
                (
                    a.index != b.index,
                    Kind::MISMATCH_MATE_REF_INDEX,
                    "Mate reference index (MRNM) does not match reference index of mate",
                ),
                (
                    a.unmapped != b.unmapped,
                    Kind::MISMATCH_FLAG_MATE_UNMAPPED,
                    "Mate unmapped flag does not match read unmapped flag of mate",
                ),
                (
                    a.cigar.is_some() && a.cigar != b.cigar,
                    Kind::MISMATCH_MATE_CIGAR_STRING,
                    "Mate CIGAR string does not match CIGAR string of mate",
                ),
            ] {
                if mismatch {
                    self.add(Diagnostic::withRecordNumber(
                        kind,
                        Some(message),
                        Some(name),
                        left.number,
                    ))?;
                }
            }
        }
        if first.first == second.first {
            let end = if first.first { "first" } else { "second" };
            self.add(Diagnostic::withRecordNumber(
                Kind::MATES_ARE_SAME_END,
                Some(&format!("Both mates are marked as {end} of pair")),
                Some(name),
                first.number,
            ))?;
        }
        Ok(())
    }
}
fn finished() -> Failure {
    Failure::Record(SAMRecordError::NullPointer(
        "Validation report has already been completed".to_owned(),
    ))
}
fn string_tag(record: &SAMRecord, tag: SAMTag) -> Result<Option<&str>> {
    match record.getAttribute(tag)? {
        None => Ok(None),
        Some(SAMTagValue::String(text)) => Ok(Some(text)),
        Some(value) => {
            let class = value.className();
            Err(SAMRecordError::ClassCast(format!("class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')")).into())
        }
    }
}
struct Quality<'a>(&'a str);
impl SamQualityRecord for Quality<'_> {
    fn getBaseQualityString(&self) -> &str {
        self.0
    }
}

struct Position {
    name: String,
    at: (i32, i32),
}

impl Checked {
    // Equivalence: EQH-VALIDATION-BATCHES
    fn pair(&self, number: i64) -> PairEndInfo {
        PairEndInfo {
            read: End {
                start: self.start,
                index: self.index,
                reverse: self.flags & 16 != 0,
                unmapped: false,
                cigar: Some(format!("{}M", self.length)),
            },
            mate: End {
                start: self.mate_start,
                index: self.mate,
                reverse: self.flags & 32 != 0,
                unmapped: false,
                cigar: self.mate_length.map(|n| format!("{n}M")),
            },
            first: self.flags & 64 != 0,
            number,
        }
    }
}

enum Pairs<O> {
    Memory(JavaHashMap<String, PairEndInfo>, O),
    Disk(Box<CoordinateSortedPairInfoMap<String, PairEndInfo, Codec, O>>),
}
#[derive(Clone)]
struct PairEndInfo {
    read: End,
    mate: End,
    first: bool,
    number: i64,
}
#[derive(Clone)]
struct End {
    start: i32,
    index: i32,
    reverse: bool,
    unmapped: bool,
    cigar: Option<String>,
}
impl PairEndInfo {
    fn new(record: &SAMRecord, number: i64) -> Result<Self> {
        Ok(Self {
            read: End {
                start: record.getAlignmentStart(),
                reverse: record.getReadNegativeStrandFlag(),
                index: record.getReferenceIndex()?,
                unmapped: record.getReadUnmappedFlag(),
                cigar: record.tryGetCigarString()?.map(str::to_owned),
            },
            mate: End {
                start: record.getMateAlignmentStart(),
                reverse: record.getMateNegativeStrandFlag()?,
                index: record.getMateReferenceIndex()?,
                unmapped: record.getMateUnmappedFlag()?,
                cigar: string_tag(record, SAMTag::MC)?.map(str::to_owned),
            },
            first: record.getFirstOfPairFlag()?,
            number,
        })
    }
}

// Mirror DataOutputStream's big-endian fields and modified UTF-8, including
// the 65535-byte string limit and the empty sentinel for a missing MC tag.
struct Codec;
fn write_text(output: &mut dyn Write, text: &str) -> io::Result<()> {
    let mut bytes = Vec::with_capacity(text.len().min(65535));
    for unit in text.encode_utf16() {
        match unit {
            1..=127 => bytes.push(unit as u8),
            0..=2047 => {
                bytes.push(0xc0 | (unit >> 6) as u8);
                bytes.push(0x80 | (unit as u8 & 63));
            }
            _ => {
                bytes.push(0xe0 | (unit >> 12) as u8);
                bytes.push(0x80 | ((unit >> 6) as u8 & 63));
                bytes.push(0x80 | (unit as u8 & 63));
            }
        }
        if bytes.len() > 65535 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Encoded string too long",
            ));
        }
    }
    output.write_all(&(bytes.len() as u16).to_be_bytes())?;
    output.write_all(&bytes)
}
fn read_bytes<const N: usize>(input: &mut dyn Read) -> io::Result<[u8; N]> {
    let mut data = [0; N];
    input.read_exact(&mut data)?;
    Ok(data)
}
fn bad_text() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid modified UTF-8")
}
fn read_text(input: &mut dyn Read) -> io::Result<String> {
    let len = u16::from_be_bytes(read_bytes(input)?) as usize;
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    if data.is_ascii() {
        return String::from_utf8(data).map_err(|_| bad_text());
    }
    let mut units = Vec::with_capacity(len);
    let mut bytes = data.into_iter();
    while let Some(byte) = bytes.next() {
        let (mut unit, extra) = match byte {
            0..=127 => (u16::from(byte), 0),
            0xc0..=0xdf => (u16::from(byte & 31), 1),
            0xe0..=0xef => (u16::from(byte & 15), 2),
            _ => return Err(bad_text()),
        };
        for _ in 0..extra {
            let next = bytes.next().ok_or_else(bad_text)?;
            if next & 0xc0 != 0x80 {
                return Err(bad_text());
            }
            unit = (unit << 6) | u16::from(next & 63);
        }
        units.push(unit);
    }
    String::from_utf16(&units).map_err(|_| bad_text())
}
impl PairInfoCodec<String, PairEndInfo> for Codec {
    fn encode(
        &mut self,
        output: &mut dyn Write,
        key: &String,
        value: &PairEndInfo,
    ) -> io::Result<()> {
        write_text(output, key)?;
        for end in [&value.read, &value.mate] {
            output.write_all(&end.start.to_be_bytes())?;
            output.write_all(&end.index.to_be_bytes())?;
            output.write_all(&[u8::from(end.reverse), u8::from(end.unmapped)])?;
            write_text(output, end.cigar.as_deref().unwrap_or_default())?;
        }
        output.write_all(&[u8::from(value.first)])?;
        output.write_all(&value.number.to_be_bytes())
    }
    fn decode(&mut self, input: &mut dyn Read) -> io::Result<(String, PairEndInfo)> {
        let key = read_text(input)?;
        let mut end = || -> io::Result<End> {
            let start = i32::from_be_bytes(read_bytes(input)?);
            let index = i32::from_be_bytes(read_bytes(input)?);
            let [reverse, unmapped] = read_bytes(input)?;
            Ok(End {
                start,
                index,
                reverse: reverse != 0,
                unmapped: unmapped != 0,
                cigar: Some(read_text(input)?),
            })
        };
        let read = end()?;
        let mut mate = end()?;
        mate.cigar = mate.cigar.filter(|s| !s.is_empty());
        let first = read_bytes::<1>(input)?[0] != 0;
        let number = i64::from_be_bytes(read_bytes(input)?);
        Ok((
            key,
            PairEndInfo {
                read,
                mate,
                first,
                number,
            },
        ))
    }
}

// InMemoryPairEndInfoMap.iterator() returns an anonymous closeable iterator.
// Only explicit removal copies a name. A failed next leaves the last entry available.
struct MemoryPairIterator<'a, V> {
    entries: std::iter::Peekable<Ordered<'a, String, V>>,
    current: Option<&'a String>,
    removed: Vec<String>,
}

impl<'a, V> MemoryPairIterator<'a, V> {
    fn hasNext(&mut self) -> bool {
        self.entries.peek().is_some()
    }
    fn next(&mut self) -> std::result::Result<(&'a String, &'a V), PairInfoMapError> {
        let entry = self.entries.next().ok_or(PairInfoMapError::NoSuchElement)?;
        self.current = Some(entry.0);
        Ok(entry)
    }
    // The Java validator only reads the iterator. The private iterator itself
    // supports removal and throws a message-less IllegalStateException.
    #[allow(dead_code)]
    fn remove(&mut self) -> std::result::Result<(), &'static str> {
        let key = self
            .current
            .take()
            .ok_or("java.lang.IllegalStateException")?;
        self.removed.push(key.clone());
        Ok(())
    }
    fn close(&mut self) {}
}

// The caller lends both maps exclusively. Apply all removals before returning
// either a value or an error, once the snapshot no longer borrows their entries.
fn visit_unmatched<V, O: PairInfoOrder<String>>(
    map: &mut JavaHashMap<String, V>,
    order: &mut O,
    visit: impl FnOnce(&mut MemoryPairIterator<'_, V>) -> Result<()>,
) -> Result<()> {
    let keys = order.keys(false)?;
    let (result, removed) = {
        let mut it = MemoryPairIterator {
            entries: ordered(map, keys.as_deref())?.peekable(),
            current: None,
            removed: Vec::new(),
        };
        let result = visit(&mut it);
        it.close();
        (result, it.removed)
    };
    if !removed.is_empty() {
        for name in &removed {
            order.update(name, false)?;
        }
        // Iterator removal preserves the iteration chain of a colliding bucket.
        map.retain(|name, _| !removed.contains(name));
    }
    result
}

#[cfg(test)]
mod memory_pair_iterator_tests {
    use super::*;

    #[test]
    fn empty_has_no_last_entry() {
        let mut map = JavaHashMap::<String, u32>::new();
        let mut order = ();
        visit_unmatched(&mut map, &mut order, |it| {
            assert!(!it.hasNext());
            assert_eq!(it.remove(), Err("java.lang.IllegalStateException"));
            assert!(matches!(it.next(), Err(PairInfoMapError::NoSuchElement)));
            assert_eq!(it.remove(), Err("java.lang.IllegalStateException"));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn failed_next_retains_the_last_returned_entry() {
        let mut map = JavaHashMap::new();
        let mut order = ();
        let key = String::from("one");
        order.update(&key, true).unwrap();
        map.put(key, 17_u32);
        let result = visit_unmatched(&mut map, &mut order, |it| {
            assert_eq!(*it.next()?.1, 17);
            it.close();
            assert!(matches!(it.next(), Err(PairInfoMapError::NoSuchElement)));
            assert_eq!(it.remove(), Ok(()));
            assert_eq!(it.remove(), Err("java.lang.IllegalStateException"));
            Err(Failure::MaxOutputExceeded)
        });
        assert!(matches!(result, Err(Failure::MaxOutputExceeded)));
        assert!(map.is_empty());
    }

    #[test]
    fn tree_removal_keeps_the_remaining_iteration_chain() {
        let mut map = JavaHashMap::new();
        let mut order = ();
        for i in 0..11_u32 {
            let key = (0..8)
                .rev()
                .map(|j| if i & (1 << j) == 0 { "Aa" } else { "BB" })
                .collect::<String>();
            order.update(&key, true).unwrap();
            map.put(key, i);
        }
        visit_unmatched(&mut map, &mut order, |it| {
            assert_eq!(it.remove(), Err("java.lang.IllegalStateException"));
            assert_eq!(*it.next()?.1, 3);
            assert_eq!(it.remove(), Ok(()));
            assert_eq!(it.remove(), Err("java.lang.IllegalStateException"));
            while it.hasNext() {
                it.next()?;
            }
            assert!(matches!(it.next(), Err(PairInfoMapError::NoSuchElement)));
            assert_eq!(it.remove(), Ok(()));
            Ok(())
        })
        .unwrap();
        let keys = order.keys(false).unwrap();
        let values: Vec<_> = ordered(&map, keys.as_deref())
            .unwrap()
            .map(|(_, v)| *v)
            .collect();
        assert_eq!(values, [0, 1, 2, 4, 5, 6, 7, 8, 9]);
        assert_eq!(map.len(), 9);
    }
}
