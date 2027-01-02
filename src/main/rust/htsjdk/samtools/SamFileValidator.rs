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
    coordinate_sorted_pair_info_map::BucketMap,
    cram::io::CRAMByteReader,
    metrics::{MetricBase, MetricsFile},
    reference::{ReferenceSequenceFile, ReferenceSequenceFileWalker},
    util::{
        BlockCompressedInputStream, FastqQualityFormat, FileContext, FileTermination, Histogram,
        HistogramKey, QualityEncodingDetector, SamQualityRecord, SequenceUtil, SequenceUtilError,
    },
    BamIndexValidator, CoordinateSortedPairInfoMap, GenomicIndexUtil, IndexValidationStringency,
    PairInfoCodec, PairInfoMapError, PairInfoOrder, PlatformValue, SAMAttributeError, SAMException,
    SAMFileHeader, SAMRecord, SAMRecordError, SAMSequenceDictionary, SAMTag, SAMTagValue, SAMUtils,
    SAMUtilsError, SAMValidationError as Diagnostic, SAMValidationErrorSeverity as Severity,
    SAMValidationErrorType as Kind, SamInputResource, SamReader, SamReaderError, SortOrder,
    ValidationStringency,
};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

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

/// Optional host services for a validation pass. Each mate map gets a fresh
/// order. Text overrides apply only to diagnostics that are actually emitted.
pub trait SamValidationHooks {
    type Order: PairInfoOrder<String>;
    fn pairOrder(&mut self) -> Self::Order;
    fn startRecords(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// Opt in only if progress never inspects or retains the record.
    /// The default preserves lazy array sharing for callbacks.
    fn ignores_progress_record(&self) -> bool {
        false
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
    has_null_group: bool,
    quality_count: i32,
    builtin_order: bool,
}
impl<W: Write> SamFileValidator<W> {
    pub fn new(out: W, maxTempFiles: i32) -> Self {
        let mut validator = Self::newWithHooks(out, maxTempFiles, ());
        validator.builtin_order = true;
        validator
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
            has_null_group: false,
            quality_count: 0,
            builtin_order: false,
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
    fn mate_order(&mut self) -> MateOrder<H::Order> {
        // Summary-only accumulation never emits a read name or enforces a
        // verbose limit. Preserve the ordinary traversal in that case. Names
        // are unique per resident map, so reordering distinct names cannot
        // change which matching ends are paired across reference partitions.
        if self.builtin_order && self.verbose {
            MateOrder::Names(Default::default())
        } else {
            MateOrder::Hook(self.hooks.pairOrder())
        }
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
                self.mate_order(),
            )?))
        } else {
            Pairs::Memory(BucketMap::new(), self.mate_order())
        };
        // A host hook may supply reference order but no per-name order.
        // Cache the bucket key for fallback sorting in summary mode. An
        // explicit key list still takes precedence in BucketMap::ordered.
        if !self.verbose {
            match &mut pairs {
                Pairs::Disk(disk) => disk.cache_name_order(),
                Pairs::Memory(map, _) => map.cache_name_order(),
            }
        }
        let mut walker = reference.map(ReferenceSequenceFileWalker::new);
        let groups = self.validate_header(
            header,
            walker.as_ref().and_then(|w| w.getSequenceDictionary()),
        )?;
        {
            let mut iter = reader.iterator()?;
            self.hooks.startRecords()?;
            let mut progress = 0;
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
                        let message = format!("SAMFormatException on record {progress}1");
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
        if programs.len() > 1 {
            // Emit one diagnostic per equal pair in left-endpoint order.
            // Java calls equals on the left ID only, never on the final ID.
            let mut remaining = HashMap::<&str, usize>::new();
            for id in programs.iter().filter_map(|p| p.getProgramGroupId()) {
                *remaining.entry(id).or_default() += 1;
            }
            for program in &programs[..programs.len() - 1] {
                let id = program.getProgramGroupId().ok_or_else(|| {
                    SAMRecordError::NullPointer(
                        r#"Cannot invoke "String.equals(Object)" because the return value of "htsjdk.samtools.SAMProgramRecord.getProgramGroupId()" is null"#.into(),
                    )
                })?;
                let count = remaining.get_mut(id).expect("counted program ID");
                *count -= 1;
                if *count > 0 && !self.ignored.contains(&Kind::DUPLICATE_PROGRAM_GROUP_ID) {
                    let message = format!("Duplicate program group id: {id}");
                    for _ in 0..*count {
                        self.report(Kind::DUPLICATE_PROGRAM_GROUP_ID, &message)?;
                    }
                }
            }
        }
        // In-memory headers can contain a null ID. Java distinguishes it
        // from the four characters "null" except when rendering a message.
        let mut groups = HashSet::new();
        self.has_null_group = false;
        for group in header.getReadGroups() {
            let id = group.getReadGroupId();
            let duplicate = match id {
                Some(name) => !groups.insert(name.to_owned()),
                None => std::mem::replace(&mut self.has_null_group, true),
            };
            if duplicate {
                let name = id.unwrap_or("null");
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
    fn records(
        &mut self,
        iter: &mut super::SamReadIterator<'_>,
        progress: &mut i64,
        pairs: &mut Pairs<MateOrder<H::Order>>,
        mut walker: Option<&mut ReferenceSequenceFileWalker<'_>>,
        order: SortOrder,
        groups: &HashSet<String>,
    ) -> Result<()> {
        let mut detector = QualityEncodingDetector::new();
        let comparator = order.getComparatorInstance();
        let mut previous: Option<SAMRecord> = None;
        let borrow_qualities = self.hooks.ignores_progress_record();
        for result in iter {
            let mut record = result?;
            // The detector accepts only non-empty, in-range scores. A miss
            // does not change it and must still take the checked getter.
            let borrowed = if borrow_qualities {
                record
                    .pending_bam_qualities()
                    .filter(|q| detector.observe_valid_phred(q))
            } else {
                None
            };
            let quality_missing = if let Some(scores) = borrowed {
                scores == [b'*' - 33]
            } else {
                match record.tryGetBaseQualities()? {
                    // One actual Phred 9 also encodes as "*" in the Java check.
                    Some(scores) if detector.observe_valid_phred(scores) => scores == [b'*' - 33],
                    _ => {
                        let text = record.getBaseQualityString()?.unwrap_or_default();
                        detector.addSamRecord(&Quality(&text))?;
                        text == "*"
                    }
                }
            };
            let number = progress.wrapping_add(1);
            let errors = if let Some(scores) = borrowed {
                SAMRecord::validate_fields_with_quality_length(
                    &mut &record,
                    false,
                    false,
                    false,
                    Some(scores.len() as i32),
                )?
            } else {
                record.isValid()?
            };
            if let Some(errors) = errors {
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
            let name = record.getReadName();
            if let (Some(cmp), Some(prev)) = (&comparator, &previous) {
                sorted = cmp.fileOrderCompare(prev, &record)? <= 0;
                if !sorted {
                    self.add(Diagnostic::withRecordNumber(Kind::RECORD_OUT_OF_ORDER,Some(&format!(
                        "The record is out of [{order}] order, prior read name [{}], prior coodinates [{}:{}]",
                        prev.getReadName().unwrap_or("null"),prev.getReferenceIndex()?,prev.getAlignmentStart())),name,number))?;
                }
            }
            match record.getReadGroup()? {
                None => self.add(Diagnostic::new(
                    Kind::RECORD_MISSING_READ_GROUP,
                    Some("A record is missing a read group"),
                    name,
                ))?,
                Some(rg)
                    if !rg
                        .getId()
                        .map_or(self.has_null_group, |id| groups.contains(id)) =>
                {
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
                if let Err(e) = self.nm(&record, number, walker.as_deref_mut()) {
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
                self.add(Diagnostic::withRecordNumber(Kind::QUALITY_NOT_STORED,Some("QUAL field is set to * (unspecified quality scores), this is allowed by the SAM specification but many tools expect reads to include qualities "),record.getReadName(),number))?;
            }
            *progress = number;
            self.hooks.progress(&record)?;
            if comparator.is_some() {
                previous = Some(record);
            }
        }
        if *progress > 0 {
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
    fn nm(
        &mut self,
        record: &SAMRecord,
        number: i64,
        walker: Option<&mut ReferenceSequenceFileWalker<'_>>,
    ) -> Result<()> {
        let Some(stored) = record.getIntegerAttribute(SAMTag::NM)? else {
            return self.add(Diagnostic::withRecordNumber(
                Kind::MISSING_TAG_NM,
                Some("NM tag (nucleotide differences) is missing"),
                record.getReadName(),
                number,
            ));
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
                self.add(Diagnostic::withRecordNumber(Kind::INVALID_TAG_NM,Some(&format!("NM tag (nucleotide differences) in file [{stored}] does not match reality [{actual}]")),record.getReadName(),number))?;
            }
        }
        Ok(())
    }
    fn secondary(&mut self, record: &SAMRecord, number: i64) -> Result<()> {
        let name = record.getReadName();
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
                .getReadBases()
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
        let name = record.getReadName();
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
        pairs: &mut Pairs<MateOrder<H::Order>>,
    ) -> Result<()> {
        let name = record.getReadName().unwrap_or_default().to_owned();
        let index = record.getReferenceIndex()?;
        let prior = match pairs {
            Pairs::Memory(map, order) => {
                order.update(&name, false)?;
                map.remove(&name)
            }
            Pairs::Disk(map) => map.remove(index, &name)?,
        };
        if let Some(first) = prior {
            // The second end is consumed before advancing the reader. Only an
            // unmatched end can escape this call into the map or its spill file.
            let current = PairEndInfo::<&str>::new(record, number)?;
            self.validate_pair(&name, &first, &current)?;
        } else {
            let current = PairEndInfo::<String>::new(record, number)?;
            match pairs {
                Pairs::Memory(map, order) => {
                    order.update(&name, true)?;
                    map.insert(name, current)
                }
                Pairs::Disk(map) => map.put(current.mate.index, name, current)?,
            }
        }
        Ok(())
    }
    fn unmatched(&mut self, pairs: Pairs<MateOrder<H::Order>>) -> Result<()> {
        let (mut unmatched, mut order) = match pairs {
            Pairs::Memory(map, order) => (map, order),
            Pairs::Disk(mut disk) => {
                // A bad mate reference can place two ends into different partitions.
                let mut pending = BucketMap::new();
                if !self.verbose {
                    pending.cache_name_order();
                }
                let mut order = self.mate_order();
                let mut iter = disk.iterator()?;
                for item in &mut iter {
                    let (name, end) = item?;
                    order.update(&name, false)?;
                    if let Some(prior) = pending.remove(&name) {
                        self.validate_pair(&name, &prior, &end)?;
                    } else {
                        order.update(&name, true)?;
                        pending.insert(name, end);
                    }
                }
                iter.close();
                (pending, order)
            }
        };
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
    fn validate_end<L: AsRef<str>, R: AsRef<str>>(
        &mut self,
        name: &str,
        left: &PairEndInfo<L>,
        right: &PairEndInfo<R>,
    ) -> Result<()> {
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
                a.cigar.is_some()
                    && a.cigar.as_ref().map(AsRef::as_ref) != b.cigar.as_ref().map(AsRef::as_ref),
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
        Ok(())
    }

    fn validate_pair<S: AsRef<str>>(
        &mut self,
        name: &str,
        first: &PairEndInfo,
        second: &PairEndInfo<S>,
    ) -> Result<()> {
        self.validate_end(name, first, second)?;
        self.validate_end(name, second, first)?;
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

enum Pairs<O> {
    Memory(BucketMap<String, PairEndInfo>, O),
    Disk(Box<CoordinateSortedPairInfoMap<String, PairEndInfo, Codec, O>>),
}
#[derive(Clone)]
struct PairEndInfo<S = String> {
    read: End<S>,
    mate: End<S>,
    first: bool,
    number: i64,
}
#[derive(Clone)]
struct End<S = String> {
    start: i32,
    index: i32,
    reverse: bool,
    unmapped: bool,
    cigar: Option<S>,
}
impl<S> PairEndInfo<S> {
    fn new<'a>(record: &'a SAMRecord, number: i64) -> Result<Self>
    where
        S: From<&'a str>,
    {
        Ok(Self {
            read: End {
                start: record.getAlignmentStart(),
                reverse: record.getReadNegativeStrandFlag(),
                index: record.getReferenceIndex()?,
                unmapped: record.getReadUnmappedFlag(),
                cigar: record.tryGetCigarString()?.map(S::from),
            },
            mate: End {
                start: record.getMateAlignmentStart(),
                reverse: record.getMateNegativeStrandFlag()?,
                index: record.getMateReferenceIndex()?,
                unmapped: record.getMateUnmappedFlag()?,
                cigar: string_tag(record, SAMTag::MC)?.map(S::from),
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
// Borrow the existing sorted snapshot. Only explicit removal copies a name.
struct MemoryPairIterator<'a, V> {
    entries: std::vec::IntoIter<(&'a String, &'a V)>,
    #[cfg(test)]
    current: Option<&'a String>,
    #[cfg(test)]
    removed: Vec<String>,
}

impl<'a, V> MemoryPairIterator<'a, V> {
    fn hasNext(&self) -> bool {
        self.entries.len() != 0
    }
    fn next(&mut self) -> std::result::Result<(&'a String, &'a V), PairInfoMapError> {
        let entry = self.entries.next().ok_or(PairInfoMapError::NoSuchElement)?;
        #[cfg(test)]
        {
            self.current = Some(entry.0);
        }
        Ok(entry)
    }
    // The Java validator only reads the iterator. The private iterator itself
    // supports removal and throws a message-less IllegalStateException.
    #[cfg(test)]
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
    map: &mut BucketMap<String, V>,
    order: &mut MateOrder<O>,
    visit: impl FnOnce(&mut MemoryPairIterator<'_, V>) -> Result<()>,
) -> Result<()> {
    let keys = order.keys(false)?;
    let mut it = MemoryPairIterator {
        entries: map.ordered(keys.as_deref())?.into_iter(),
        #[cfg(test)]
        current: None,
        #[cfg(test)]
        removed: Vec::new(),
    };
    let result = visit(&mut it);
    it.close();
    #[cfg(test)]
    {
        let removed = it.removed;
        drop(it.entries);
        for key in removed {
            match order {
                MateOrder::Names(table) => table.remove_from_iterator(&key),
                MateOrder::Hook(hook) => hook.update(&key, false)?,
            }
            map.remove(&key);
        }
    }
    result
}

// A report may stop on its first unmatched read. For the default validator,
// HashMap traversal is therefore observable even when all diagnostics have
// identical kinds. Keep explicit hook implementations as the sole authority
// over their own name and reference ordering.
enum MateOrder<O> {
    Names(Box<mate_names::Table>),
    Hook(O),
}

impl<O: PairInfoOrder<String>> PairInfoOrder<String> for MateOrder<O> {
    fn update(&mut self, key: &String, put: bool) -> io::Result<()> {
        match self {
            Self::Names(table) => {
                table.update(key, put);
                Ok(())
            }
            Self::Hook(order) => order.update(key, put),
        }
    }
    fn keys(&mut self, clear: bool) -> io::Result<Option<Vec<String>>> {
        match self {
            Self::Names(table) => Ok(table.keys(clear)),
            Self::Hook(order) => order.keys(clear),
        }
    }
    fn updateReference(&mut self, index: i32, put: bool) -> io::Result<()> {
        match self {
            Self::Names(_) => Ok(()),
            Self::Hook(order) => order.updateReference(index, put),
        }
    }
    fn references(&mut self, active: Option<i32>) -> io::Result<Option<Vec<i32>>> {
        match self {
            Self::Names(_) => Ok(None),
            Self::Hook(order) => order.references(active),
        }
    }
}

// Copyright (c) 2026 BioCode-Commons contributors. MIT license as above.
// Rotation and deletion logic adapted from RuPicard's LabelMap. This table
// retains only the live names, reusing vacant slots as mates are consumed.
// The iteration chain is distinct from the red-black search tree. A new
// node follows its parent and the balanced root becomes the first entry.
mod mate_names {
    const NIL: usize = usize::MAX;
    struct Node {
        key: String,
        hash: i32,
        parent: usize,
        child: [usize; 2],
        red: bool,
    }
    #[derive(Default)]
    struct Bin {
        order: Vec<usize>,
        tree: bool,
    }
    #[derive(Default)]
    pub(super) struct Table {
        nodes: Vec<Node>,
        bins: Vec<Bin>,
        free: Vec<usize>,
        single: String,
        occupied: bool,
    }
    impl Table {
        pub(super) fn update(&mut self, key: &str, put: bool) {
            if self.nodes.len() == self.free.len() {
                // Adjacent mates require no table and no per-read allocations.
                if !self.occupied {
                    if put {
                        self.single.clear();
                        self.single.push_str(key);
                        self.occupied = true;
                    }
                    return;
                }
                if key == self.single {
                    self.occupied = put;
                    return;
                }
                if !put {
                    return;
                }
                self.occupied = false;
                if self.bins.is_empty() {
                    self.bins.resize_with(16, Bin::default);
                }
                let first = std::mem::take(&mut self.single);
                self.insert(&first);
                self.single = first;
            }
            if put {
                self.insert(key);
            } else {
                self.remove(key, true);
            }
        }

        pub(super) fn keys(&mut self, clear: bool) -> Option<Vec<String>> {
            // A single key already has the right order in the storage map.
            if self.nodes.len() == self.free.len() {
                if clear {
                    self.occupied = false;
                }
                return None;
            }
            let keys = self
                .bins
                .iter()
                .flat_map(|bin| &bin.order)
                .map(|&id| self.nodes[id].key.clone())
                .collect();
            if clear {
                // HashMap.clear() retains the expanded bucket count.
                self.nodes.clear();
                self.free.clear();
                for bin in &mut self.bins {
                    bin.order.clear();
                    bin.tree = false;
                }
            }
            Some(keys)
        }
        fn spread(name: &str) -> i32 {
            let h = name
                .encode_utf16()
                .fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(u32::from(c)));
            (h ^ (h >> 16)) as i32
        }
        fn find(&self, b: usize, key: &str) -> Option<usize> {
            self.bins[b]
                .order
                .iter()
                .copied()
                .find(|&id| self.nodes[id].key == key)
        }
        fn insert(&mut self, key: &str) {
            let hash = Self::spread(key);
            let b = hash as usize & (self.bins.len() - 1);
            if self.find(b, key).is_some() {
                return;
            }
            let x = if let Some(x) = self.free.pop() {
                let slot = &mut self.nodes[x];
                slot.key.clear();
                slot.key.push_str(key);
                slot.hash = hash;
                x
            } else {
                self.nodes.push(Node {
                    key: key.to_owned(),
                    hash,
                    parent: NIL,
                    child: [NIL; 2],
                    red: false,
                });
                self.nodes.len() - 1
            };
            if self.bins[b].tree {
                let mut root = self.root(b);
                let parent = self.attach(&mut root, x);
                let order = &mut self.bins[b].order;
                let pos = order.iter().position(|&id| id == parent).unwrap();
                order.insert(pos + 1, x);
                self.front(b, root);
            } else {
                self.bins[b].order.push(x);
                if self.bins[b].order.len() > 8 {
                    if self.bins.len() < 64 {
                        self.grow();
                    } else {
                        self.treeify(b);
                    }
                }
            }
            if self.nodes.len() - self.free.len() > self.bins.len() / 4 * 3
                && self.bins.len() < (1 << 30)
            {
                self.grow();
            }
        }
        fn grow(&mut self) {
            let old = std::mem::take(&mut self.bins);
            let n = old.len();
            self.bins.resize_with(2 * n, Bin::default);
            for (i, bin) in old.into_iter().enumerate() {
                for x in bin.order {
                    let b = self.nodes[x].hash as usize & (2 * n - 1);
                    self.bins[b].order.push(x);
                }
                if bin.tree {
                    let split =
                        !self.bins[i].order.is_empty() && !self.bins[i + n].order.is_empty();
                    for b in [i, i + n] {
                        if self.bins[b].order.len() > 6 {
                            if split {
                                self.treeify(b);
                            } else {
                                self.bins[b].tree = true;
                            }
                        }
                    }
                }
            }
        }
        fn front(&mut self, b: usize, root: usize) {
            let order = &mut self.bins[b].order;
            let pos = order.iter().position(|&x| x == root).unwrap();
            order[..=pos].rotate_right(1);
        }
        fn treeify(&mut self, b: usize) {
            let mut root = NIL;
            for i in 0..self.bins[b].order.len() {
                let x = self.bins[b].order[i];
                self.attach(&mut root, x);
            }
            self.bins[b].tree = true;
            self.front(b, root);
        }
        fn red(&self, x: usize) -> bool {
            x != NIL && self.nodes[x].red
        }
        fn side(&self, parent: usize, x: usize) -> usize {
            usize::from(self.nodes[parent].child[1] == x)
        }
        fn replace(&mut self, root: &mut usize, x: usize, y: usize) {
            let p = self.nodes[x].parent;
            if p == NIL {
                *root = y;
                if y != NIL {
                    self.nodes[y].red = false;
                }
            } else {
                let d = self.side(p, x);
                self.nodes[p].child[d] = y;
            }
            if y != NIL {
                self.nodes[y].parent = p;
            }
        }
        // Promote the child on side d. Side 0 is left and side 1 is right.
        fn rotate(&mut self, root: &mut usize, x: usize, d: usize) {
            let y = self.nodes[x].child[d];
            let middle = self.nodes[y].child[1 - d];
            self.replace(root, x, y);
            self.nodes[x].child[d] = middle;
            if middle != NIL {
                self.nodes[middle].parent = x;
            }
            self.nodes[y].child[1 - d] = x;
            self.nodes[x].parent = y;
        }
        fn attach(&mut self, root: &mut usize, mut x: usize) -> usize {
            self.nodes[x].child = [NIL; 2];
            self.nodes[x].parent = NIL;
            self.nodes[x].red = *root != NIL;
            if *root == NIL {
                *root = x;
                return NIL;
            }
            let mut parent = *root;
            loop {
                let a = &self.nodes[x];
                let b = &self.nodes[parent];
                let cmp = a
                    .hash
                    .cmp(&b.hash)
                    .then_with(|| a.key.encode_utf16().cmp(b.key.encode_utf16()));
                let d = usize::from(cmp.is_gt());
                let next = self.nodes[parent].child[d];
                if next == NIL {
                    self.nodes[parent].child[d] = x;
                    self.nodes[x].parent = parent;
                    break;
                }
                parent = next;
            }
            while self.red(self.nodes[x].parent) {
                let p = self.nodes[x].parent;
                let g = self.nodes[p].parent;
                let d = self.side(g, p);
                let u = self.nodes[g].child[1 - d];
                if self.red(u) {
                    self.nodes[p].red = false;
                    self.nodes[u].red = false;
                    self.nodes[g].red = true;
                    x = g;
                } else {
                    let top = if self.nodes[p].child[1 - d] == x {
                        self.rotate(root, p, 1 - d);
                        x
                    } else {
                        p
                    };
                    self.nodes[top].red = false;
                    self.nodes[g].red = true;
                    self.rotate(root, g, d);
                    break;
                }
            }
            self.nodes[*root].red = false;
            parent
        }
        #[cfg(test)]
        pub(super) fn remove_from_iterator(&mut self, label: &str) {
            if self.nodes.len() == self.free.len() {
                self.update(label, false);
            } else {
                self.remove(label, false);
            }
        }
        fn root(&self, b: usize) -> usize {
            // Iterator.remove does not move the new root to the list head.
            let mut x = self.bins[b].order[0];
            while self.nodes[x].parent != NIL {
                x = self.nodes[x].parent;
            }
            x
        }
        fn remove(&mut self, label: &str, movable: bool) {
            let b = Self::spread(label) as usize & (self.bins.len() - 1);
            let Some(mut x) = self.find(b, label) else {
                return;
            };
            self.bins[b].order.retain(|&id| id != x);
            if !self.bins[b].tree || self.bins[b].order.is_empty() {
                self.bins[b].tree = false;
                self.free.push(x);
                return;
            }
            let mut root = self.root(b);
            // Only ordinary key removal can untreeify based on tree shape.
            let [left, right] = self.nodes[root].child;
            if movable && (right == NIL || left == NIL || self.nodes[left].child[0] == NIL) {
                self.bins[b].tree = false;
                self.free.push(x);
                return;
            }
            let [l, r] = self.nodes[x].child;
            if l != NIL && r != NIL {
                let mut s = r;
                while self.nodes[s].child[0] != NIL {
                    s = self.nodes[s].child[0];
                }
                // Preserve the successor's iteration position while moving its payload.
                self.nodes[x].key = std::mem::take(&mut self.nodes[s].key);
                self.nodes[x].hash = self.nodes[s].hash;
                let pos = self.bins[b].order.iter().position(|&id| id == s).unwrap();
                self.bins[b].order[pos] = x;
                x = s;
            }
            let [l, r] = self.nodes[x].child;
            let replacement = if l != NIL {
                l
            } else if r != NIL {
                r
            } else {
                x
            };
            if replacement != x {
                self.replace(&mut root, x, replacement);
            }
            if !self.nodes[x].red {
                self.balance_delete(&mut root, replacement);
            }
            if replacement == x {
                self.replace(&mut root, x, NIL);
            }
            if movable {
                self.front(b, root);
            }
            self.free.push(x);
        }
        fn balance_delete(&mut self, root: &mut usize, mut x: usize) {
            while x != *root && !self.red(x) {
                let p = self.nodes[x].parent;
                let d = self.side(p, x);
                let other = 1 - d;
                let mut s = self.nodes[p].child[other];
                if self.red(s) {
                    self.nodes[s].red = false;
                    self.nodes[p].red = true;
                    self.rotate(root, p, other);
                    s = self.nodes[p].child[other];
                }
                if s == NIL {
                    x = p;
                    continue;
                }
                let near = self.nodes[s].child[d];
                let far = self.nodes[s].child[other];
                if !self.red(near) && !self.red(far) {
                    self.nodes[s].red = true;
                    x = p;
                    continue;
                }
                if !self.red(far) {
                    self.nodes[near].red = false;
                    self.nodes[s].red = true;
                    self.rotate(root, s, d);
                    s = self.nodes[p].child[other];
                }
                self.nodes[s].red = self.nodes[p].red;
                self.nodes[p].red = false;
                let far = self.nodes[s].child[other];
                if far != NIL {
                    self.nodes[far].red = false;
                }
                self.rotate(root, p, other);
                x = *root;
            }
            self.nodes[x].red = false;
        }
    }
}

#[cfg(test)]
mod memory_pair_iterator_tests {
    use super::*;

    #[test]
    fn empty_has_no_last_entry() {
        let mut map = BucketMap::<String, u32>::new();
        let mut order = MateOrder::<()>::Names(Default::default());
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
        let mut map = BucketMap::new();
        let mut order = MateOrder::<()>::Names(Default::default());
        let key = String::from("one");
        order.update(&key, true).unwrap();
        map.insert(key, 17_u32);
        let result = visit_unmatched(&mut map, &mut order, |it| {
            assert_eq!(*it.next()?.1, 17);
            it.close();
            assert!(matches!(it.next(), Err(PairInfoMapError::NoSuchElement)));
            assert_eq!(it.remove(), Ok(()));
            assert_eq!(it.remove(), Err("java.lang.IllegalStateException"));
            Err(Failure::MaxOutputExceeded)
        });
        assert!(matches!(result, Err(Failure::MaxOutputExceeded)));
        assert!(map.entries().is_empty());
    }

    #[test]
    fn tree_removal_keeps_the_remaining_iteration_chain() {
        let mut map = BucketMap::new();
        let mut order = MateOrder::<()>::Names(Default::default());
        for i in 0..11_u32 {
            let key = (0..8)
                .rev()
                .map(|j| if i & (1 << j) == 0 { "Aa" } else { "BB" })
                .collect::<String>();
            order.update(&key, true).unwrap();
            map.insert(key, i);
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
        let values: Vec<_> = map
            .ordered(keys.as_deref())
            .unwrap()
            .into_iter()
            .map(|(_, v)| *v)
            .collect();
        assert_eq!(values, [0, 1, 2, 4, 5, 6, 7, 8, 9]);
        assert_eq!(map.entries().len(), 9);
    }
}
