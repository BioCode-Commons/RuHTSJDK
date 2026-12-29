/*
 * Copyright (c) 2012 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! Shared VCF 3 and VCF 4 text reader. A deferred genotype parser retains its
//! own raw sample text, site alleles and position. The codec's current line
//! number and header remain visible to deferred parses, as in HTSJDK.
#![allow(non_snake_case, deprecated)]
use super::{
    VCFAltHeaderLine, VCFConstants as C, VCFContigHeaderLine, VCFEncoderError, VCFFilterHeaderLine,
    VCFFormatHeaderLine, VCFHeader, VCFHeaderLine, VCFHeaderLineError, VCFHeaderVersion as Version,
    VCFInfoHeaderLine, VCFMetaHeaderLine, VCFMetadataLine as Line, VCFPedigreeHeaderLine,
    VCFPercentEncodedTextTransformer, VCFSampleHeaderLine, VCFStandardHeaderLines, VCFUtils,
    VCFUtilsError, VariantSite, HEADER_FIELDS,
};
use crate::htsjdk::{
    samtools::{
        util::{fast_hash::FastHashMap, BlockCompressedInputStream, FormatUtil, IOUtil},
        Defaults,
    },
    tribble::{
        index::tabix::TabixFormat,
        lines_ahead::{Job, Kept, LineDecoder, Lines, LinesAhead, RecordsAhead, FIRST},
        readers::LineIterator,
        util::ParsingUtils,
        TribbleException,
    },
    variant::variantcontext::{
        Allele, AlleleError, Genotype, GenotypeBuilder, GenotypeError, GenotypeLikelihoods,
        GenotypeLikelihoodsError, GenotypesContext, GenotypesContextError, InfoTypes, LazyData,
        LazyGenotypesContext, SharedLookup, VariantAttributes, VariantContext,
        VariantContextBuilder, VariantContextError, VariantType,
    },
};
use java_behavior::hash_map::JavaHashSet;
use std::{
    borrow::Cow,
    cell::Cell,
    collections::{HashMap, HashSet},
    fmt,
    fs::File,
    io::{self, Read},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFCodecError {
    class: &'static str,
    message: Option<String>,
}
use VCFCodecError as Error;
impl Error {
    pub(super) fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
        }
    }
    fn malformed(line: i32, message: impl fmt::Display) -> Self {
        TribbleException::new(format!(
            "The provided VCF file is malformed at approximately line number {line}: {message}"
        ))
        .into()
    }
    fn header(message: impl AsRef<str>) -> Self {
        TribbleException::invalidHeader(message.as_ref()).into()
    }
    fn bounds(message: impl Into<String>) -> Self {
        Self::new("java.lang.ArrayIndexOutOfBoundsException", message)
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.className()))
    }
}
impl std::error::Error for Error {}
impl From<TribbleException> for Error {
    fn from(e: TribbleException) -> Self {
        Self {
            class: e.getClassName(),
            message: e.getMessageOption(),
        }
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::new("java.io.IOException", e.to_string())
    }
}
macro_rules! convert_error {
    ($($ty:ty),+) => {$(
        impl From<$ty> for Error {
            fn from(e:$ty)->Self { Self::new(e.className(),e.getMessage()) }
        }
    )+};
}
convert_error!(
    VCFHeaderLineError,
    VCFUtilsError,
    GenotypeError,
    AlleleError
);
macro_rules! convert_optional_error {
    ($($ty:ty),+) => {$(
        impl From<$ty> for Error {
            fn from(e:$ty)->Self {
                Self{class:e.className().into(),message:e.getMessage().map(String::from)}
            }
        }
    )+};
}
convert_optional_error!(VCFEncoderError, GenotypesContextError, VariantContextError);
impl From<GenotypeLikelihoodsError> for Error {
    fn from(e: GenotypeLikelihoodsError) -> Self {
        Self {
            class: e.className(),
            message: e.getMessage(),
        }
    }
}
impl From<Error> for GenotypesContextError {
    fn from(e: Error) -> Self {
        Self::Decode {
            class: e.class,
            message: e.message,
        }
    }
}

/// The parts of a FORMAT column, kept for the next record with the same column.
#[derive(Default)]
struct FormatColumn {
    text: String,
    keys: Vec<Arc<str>>,
}

#[derive(Default)]
struct ParserState {
    /// Keep only unphased alleles and these extended fields of a genotype. The others are read
    /// and checked all the same.
    retained_format: Option<&'static [&'static str]>,
    header: Option<Arc<VCFHeader>>,
    /// How often the header was set. A clone of the codec can do that during a scan.
    headers: u64,
    version: Option<Version>,
    line: i32,
    // The Java codec allocates each split buffer on first use and keeps
    // its original length, including across calls to setVCFHeader.
    fields: Vec<String>,
    last: LastLine,
    genotype_slots: Option<usize>,
    sample_names: Arc<Vec<Arc<str>>>,
    lookup: Option<SharedLookup>,
    format: FormatColumn,
    contig: Option<Arc<str>>,
    /// How many lazy genotypes were decoded since the last job.
    decoded: usize,
    /// How many records since the last job came with an INFO field that isn't split.
    whole: usize,
}

#[derive(Clone)]
pub struct AbstractVCFCodec {
    legacy: bool,
    header: Option<Arc<VCFHeader>>,
    info: Arc<InfoTypes>,
    version: Option<Version>,
    state: Arc<Mutex<ParserState>>,
    name: Option<Arc<str>>,
    modify: bool,
    remap: Option<String>,
    optimistic: bool,
    /// The INFO fields that records get. None stands for all.
    keep_info: Option<fn(&str) -> bool>,
}

impl AbstractVCFCodec {
    pub const MAX_ALLELE_SIZE_BEFORE_WARNING: i32 = 1 << 20;
    pub const NUM_STANDARD_FIELDS: usize = 8;
    pub(super) fn new(legacy: bool) -> Self {
        Self {
            legacy,
            header: None,
            info: Arc::default(),
            version: None,
            state: Arc::default(),
            name: Some("Unknown".into()),
            modify: true,
            remap: None,
            optimistic: Defaults::OPTIMISTIC_VCF_4_4,
            keep_info: None,
        }
    }
    /// Read records with END, the INFO fields that `keep_info` accepts, and the extended
    /// genotype fields in `keys`.
    pub(super) fn project(&mut self, keep_info: fn(&str) -> bool, keys: &'static [&'static str]) {
        self.keep_info = Some(keep_info);
        self.position().retained_format = Some(keys);
    }
    fn position(&self) -> MutexGuard<'_, ParserState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn getName(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn setName<'a>(&mut self, name: impl Into<Option<&'a str>>) {
        self.name = name.into().map(Arc::from);
    }
    pub fn getHeader(&self) -> Option<&VCFHeader> {
        self.header.as_deref()
    }
    pub fn getVersion(&self) -> Option<Version> {
        self.version
    }
    pub fn disableOnTheFlyModifications(&mut self) {
        self.modify = false;
    }
    pub fn setRemappedSampleName<'a>(&mut self, name: impl Into<Option<&'a str>>) {
        self.remap = name.into().map(str::to_owned);
    }
    /// Native counterpart of the optimistic_vcf_4_4 system property.
    pub fn setOptimisticVCF44(&mut self, allow: bool) {
        self.optimistic = allow;
    }
    pub fn getTabixFormat(&self) -> TabixFormat {
        TabixFormat::VCF
    }

    fn validate_transition(&self, header: &VCFHeader, version: Version) -> Result<(), Error> {
        VCFHeader::validateVersionTransition(self.version, version)?;
        if let (Some(previous), Some(next_version)) = (&self.header, header.getVCFHeaderVersion()) {
            VCFHeader::validateVersionTransition(previous.getVCFHeaderVersion(), next_version)?;
        }
        Ok(())
    }
    pub fn setVCFHeader(
        &mut self,
        newHeader: impl Into<Arc<VCFHeader>>,
        newVersion: Version,
    ) -> Result<Arc<VCFHeader>, Error> {
        let mut header = newHeader.into();
        self.validate_transition(&header, newVersion)?;
        if self.modify {
            header = Arc::new(VCFStandardHeaderLines::repairStandardHeaderLines(&header)?);
            self.validate_transition(&header, newVersion)?;
        }
        self.info = Arc::new(InfoTypes::from(&*header));
        self.header = Some(header.clone());
        self.version = Some(newVersion);
        let mut state = self.position();
        state.sample_names = Arc::default();
        state.lookup = None;
        state.header = Some(header.clone());
        state.headers += 1;
        state.version = self.version;
        Ok(header)
    }
    pub fn getAltHeaderLine(
        &self,
        line: &str,
        version: Version,
    ) -> Result<VCFAltHeaderLine, Error> {
        Ok(VCFAltHeaderLine::new(line, version)?)
    }
    pub fn getPedigreeHeaderLine(
        &self,
        line: &str,
        version: Version,
    ) -> Result<VCFPedigreeHeaderLine, Error> {
        Ok(VCFPedigreeHeaderLine::new(line, version)?)
    }
    pub fn getMetaHeaderLine(
        &self,
        line: &str,
        version: Version,
    ) -> Result<VCFMetaHeaderLine, Error> {
        Ok(VCFMetaHeaderLine::new(line, version)?)
    }
    pub fn getSampleHeaderLine(
        &self,
        line: &str,
        version: Version,
    ) -> Result<VCFSampleHeaderLine, Error> {
        Ok(VCFSampleHeaderLine::new(line, version)?)
    }
    fn parse_columns(&self, line: &str, samples: &mut Vec<String>) -> Result<(), Error> {
        let names: Vec<_> = line[1..].trim_end_matches('\t').split('\t').collect();
        if names.len() < Self::NUM_STANDARD_FIELDS {
            return Err(Error::header(format!(
                "there are not enough columns present in the header line: {line}"
            )));
        }
        for (field, &name) in HEADER_FIELDS::values().iter().zip(&names) {
            let column = HEADER_FIELDS::valueOf(name).map_err(|_| {
                Error::header(format!(
                    "unknown column name '{name}'; it does not match a legal column header name."
                ))
            })?;
            if column != *field {
                return Err(Error::header(format!(
                    "we were expecting column name '{}' but we saw '{name}'",
                    field.name()
                )));
            }
        }
        if let Some(&field) = names.get(Self::NUM_STANDARD_FIELDS) {
            if field != "FORMAT" {
                return Err(Error::header(format!(
                    "we were expecting column name 'FORMAT' but we saw '{field}'"
                )));
            }
            let mut seen: HashSet<_> = samples.iter().cloned().collect();
            for &name in &names[9..] {
                if seen.insert(name.to_owned()) {
                    samples.push(name.to_owned());
                }
            }
            if samples.is_empty() {
                return Err(Error::header(
                    "The FORMAT field was provided but there is no genotype/sample data",
                ));
            }
        }
        if let Some(remap) = &self.remap {
            if samples.len() != 1 {
                let count = if samples.is_empty() { "no" } else { "multiple" };
                return Err(TribbleException::new(format!("Cannot remap sample name to {remap} because {count} samples are specified in the VCF header, and on-the-fly sample name remapping is only supported for single-sample VCFs")).into());
            }
            samples[0].clone_from(remap);
        }
        Ok(())
    }
    pub fn parseHeaderFromLines(
        &mut self,
        headerStrings: &[impl AsRef<str>],
        version: Version,
    ) -> Result<Arc<VCFHeader>, Error> {
        self.version = Some(version);
        let mut meta = Vec::new();
        let mut samples = Vec::new();
        let mut contig = 0;
        for text in headerStrings {
            let line = text.as_ref();
            if !line.starts_with("##") {
                if !line.starts_with('#') {
                    return Err(Error::header(format!(
                        "there are not enough columns present in the header line: {line}"
                    )));
                }
                self.parse_columns(line, &mut samples)?;
                continue;
            }
            // HTSJDK skips one UTF-16 unit behind the prefix, whatever it is. The second half of a
            // character of two units stays, and Java prints it as a question mark.
            let after = |prefix: &str| {
                let mut rest = line[prefix.len()..].chars();
                let skipped = rest.next();
                let half = skipped.is_some_and(|c| c.len_utf16() == 2);
                skipped
                    .map(|_| {
                        if half {
                            Cow::from(format!("?{}", rest.as_str()))
                        } else {
                            rest.as_str().into()
                        }
                    })
                    .ok_or_else(|| {
                        Error::new(
                            "java.lang.StringIndexOutOfBoundsException",
                            format!(
                                "begin {}, end {}, length {}",
                                prefix.len() + 1,
                                line.len(),
                                line.len()
                            ),
                        )
                    })
            };
            let declaration = if line.starts_with(C::INFO_HEADER_START) {
                Line::Info(VCFInfoHeaderLine::parse(
                    &after(C::INFO_HEADER_START)?,
                    version,
                )?)
            } else if line.starts_with(C::FILTER_HEADER_START) {
                Line::Filter(VCFFilterHeaderLine::parse(
                    &after(C::FILTER_HEADER_START)?,
                    version,
                )?)
            } else if line.starts_with(C::FORMAT_HEADER_START) {
                Line::Format(VCFFormatHeaderLine::parse(
                    &after(C::FORMAT_HEADER_START)?,
                    version,
                )?)
            } else if line.starts_with(C::CONTIG_HEADER_START) {
                let value = VCFContigHeaderLine::new(
                    &after(C::CONTIG_HEADER_START)?,
                    version,
                    &C::CONTIG_HEADER_START[2..],
                    contig,
                )?;
                contig += 1;
                Line::Contig(value)
            } else if line.starts_with(C::ALT_HEADER_START) {
                Line::Alt(self.getAltHeaderLine(&after(C::ALT_HEADER_START)?, version)?)
            } else if line.starts_with(C::PEDIGREE_HEADER_START) && version >= Version::VCF4_3 {
                Line::Pedigree(
                    self.getPedigreeHeaderLine(&after(C::PEDIGREE_HEADER_START)?, version)?,
                )
            } else if line.starts_with(C::META_HEADER_START) {
                Line::Meta(self.getMetaHeaderLine(&after(C::META_HEADER_START)?, version)?)
            } else if line.starts_with(C::SAMPLE_HEADER_START) {
                Line::Sample(self.getSampleHeaderLine(&after(C::SAMPLE_HEADER_START)?, version)?)
            } else if let Some((key, value)) = line[2..].split_once('=') {
                Line::Plain(VCFHeaderLine::new(key, value)?)
            } else {
                continue;
            };
            meta.push(declaration);
        }
        self.setVCFHeader(VCFHeader::withVersion(version, meta, samples)?, version)
    }

    pub fn readActualHeader(
        &mut self,
        source: &mut dyn LineIterator,
    ) -> Result<Arc<VCFHeader>, Error> {
        self.read_header(source, std::convert::identity)
    }

    // Feature readers need the original stream error, including its kind.
    // The public codec API instead reports all failures as VCFCodecError.
    pub(super) fn read_header<E: From<io::Error>>(
        &mut self,
        source: &mut dyn LineIterator,
        codec_error: impl Fn(Error) -> E,
    ) -> Result<Arc<VCFHeader>, E> {
        let mut lines = Vec::new();
        let mut found = None;
        while source.hasNext()? {
            let Some(line) = source.peek()? else { break };
            {
                let mut state = self.position();
                state.line = state.line.wrapping_add(1);
            }
            if let Some(data) = line.strip_prefix("##") {
                if let Some((key, value)) = data.trim_end_matches('=').split_once('=') {
                    if !value.contains('=') && Version::isFormatString(key) {
                        let mut version = Version::toHeaderVersion(value).ok_or_else(|| {
                            codec_error(Error::header(format!(
                                "{value} is not a supported version"
                            )))
                        })?;
                        if !self.legacy {
                            self.version = Some(version);
                            if self.optimistic && version == Version::VCF4_4 {
                                version = Version::VCF4_3;
                                self.version = Some(version);
                            }
                        }
                        let supported = if self.legacy {
                            version <= Version::VCF3_3
                        } else {
                            (Version::VCF4_0..=Version::VCF4_3).contains(&version)
                        };
                        if !supported {
                            let family = if self.legacy { 3 } else { 4 };
                            return Err(codec_error(Error::header(format!("This codec is strictly for VCFv{family} and does not support {value}"))));
                        }
                        found = Some(version);
                    }
                }
                lines.push(source.nextLine()?);
            } else if line.starts_with('#') {
                let version = found.ok_or_else(|| {
                    codec_error(Error::header(
                        "We never saw a header line specifying VCF version",
                    ))
                })?;
                lines.push(source.nextLine()?);
                return self
                    .parseHeaderFromLines(&lines, version)
                    .map_err(codec_error);
            } else {
                break;
            }
        }
        Err(codec_error(Error::header("We never saw the required CHROM header line (starting with one #) for the input VCF file")))
    }

    pub fn parseFilters(&self, field: &str) -> Result<Option<Vec<String>>, Error> {
        parse_filters(field, self.legacy, self.position().line)
    }
    pub fn decode(&mut self, line: &str) -> Result<Option<VariantContext>, Error> {
        self.decode_line(line, true)
    }
    pub fn decodeLoc(&mut self, line: &str) -> Result<Option<VariantContext>, Error> {
        self.decode_line(line, false)
    }
    // Equivalence: EQH-SITE-READER
    /// The place and type of the record in a line, or None if only `decode` can tell.
    ///
    /// It returns a site only for lines that `decode` accepts for certain: every check that
    /// `decode` makes is met by a simple form of the column. The record then ends with its
    /// reference allele, since the text END does not occur in its INFO column. `decode` has
    /// to have read a line before, because the first one fixes the size of the split buffer.
    /// The columns of a line seen here are not kept for the messages of deferred genotypes:
    /// no record leaves this function that could defer them.
    pub(super) fn plain_site(&self, line: &str) -> Option<VariantSite> {
        fn plain_bases(allele: &[u8]) -> bool {
            !allele.is_empty()
                && allele
                    .iter()
                    .all(|b| matches!(b, b'A' | b'C' | b'G' | b'T' | b'N'))
        }
        fn plain_quality(text: &str) -> bool {
            let mut points = 0;
            text == C::MISSING_VALUE_v4
                || (text.len() <= 18
                    && text.starts_with(|c: char| c.is_ascii_digit())
                    && text.ends_with(|c: char| c.is_ascii_digit())
                    && text.bytes().all(|b| {
                        points += i32::from(b == b'.');
                        b.is_ascii_digit() || b == b'.'
                    })
                    && points <= 1)
        }
        if self.legacy {
            return None;
        }
        let header = self.header.as_deref()?;
        let expected = if header.hasGenotypingData() {
            if !header.samplesWereAlreadySorted() {
                return None;
            }
            9
        } else {
            8
        };
        let mut columns = line.splitn(expected, '\t');
        let contig = columns
            .next()
            .filter(|s| !s.is_empty() && !s.starts_with('#'))?;
        let start = short_number(columns.next()?)?;
        columns.next().filter(|id| !id.is_empty())?;
        let reference = columns.next()?.as_bytes();
        let alternates = columns.next()?.as_bytes();
        columns
            .next()
            .filter(|s| !s.is_empty() && plain_quality(s))?;
        columns
            .next()
            .filter(|s| matches!(*s, C::UNFILTERED | C::PASSES_FILTERS_v4))?;
        let info = columns.next()?;
        let info = if expected == 8 {
            // The last column of a site may hold more tabs, which decode rejects.
            info.as_bytes()
        } else {
            columns.next()?;
            info.as_bytes()
        };
        if info.is_empty()
            || memchr::memchr2(b'\t', b' ', info).is_some()
            || memchr::memmem::find(info, C::END_KEY.as_bytes()).is_some()
            || !plain_bases(reference)
            || reference.len() > i32::MAX as usize / 4
        {
            return None;
        }
        let kind = if let ([_], [alternate]) = (reference, alternates) {
            if !plain_bases(alternates) || *alternate == reference[0] {
                return None;
            }
            VariantType::SNP
        } else {
            for (i, allele) in alternates.split(|b| *b == b',').enumerate() {
                let mut before = alternates.split(|b| *b == b',').take(i);
                if !plain_bases(allele) || allele == reference || before.any(|a| a == allele) {
                    return None;
                }
            }
            let lengths = alternates
                .split(|b| *b == b',')
                .map(|a| Some(a.len() as i32));
            VariantContext::type_of(reference.len() as i32, lengths)
        };
        let mut state = self.position();
        if state.fields.len() != expected {
            return None;
        }
        let contig = Arc::clone(state.contig.as_ref().filter(|last| &***last == contig)?);
        state.line = state.line.wrapping_add(1);
        Some(VariantSite {
            contig,
            start,
            end: start.wrapping_add(reference.len() as i32).wrapping_sub(1),
            kind,
        })
    }
    /// Count a line that another codec has read and checked.
    pub(super) fn advanceValidatedReference(&self) {
        let mut state = self.position();
        state.line = state.line.wrapping_add(1);
    }
    /// Count a line of ten columns that goes to an encoder as text, and keep it for the messages
    /// of deferred genotypes. If the split buffer has another size, `decode` has to read the line.
    pub(super) fn observeEncodedBlock(&mut self, line: &str) -> bool {
        if let Some(lock) = Arc::get_mut(&mut self.state) {
            // Only deferred genotypes look at the last line, and there are none.
            let state = lock.get_mut().unwrap_or_else(|e| e.into_inner());
            if !state.fields.is_empty() && state.fields.len() != 9 {
                return false;
            }
            state.line = state.line.wrapping_add(1);
            return true;
        }
        let mut state = self.position();
        if state.fields.is_empty() {
            state.fields.resize_with(9, String::new);
        }
        if state.fields.len() != 9 {
            return false;
        }
        state.last.batch = None;
        state.last.text.clear();
        state.last.text.push_str(line);
        state.line = state.line.wrapping_add(1);
        true
    }
    fn decode_line(
        &self,
        line: &str,
        include_genotypes: bool,
    ) -> Result<Option<VariantContext>, Error> {
        if line.starts_with('#') {
            return Ok(None);
        }
        let header = self.header.as_deref().ok_or_else(|| {
            TribbleException::new("VCF Header cannot be null when decoding a record")
        })?;
        let mut parts = [""; 9];
        let (n, line_no, contig) = {
            let mut state = self.position();
            if state.fields.is_empty() {
                state
                    .fields
                    .resize_with(header.getColumnCount().min(9) as usize, String::new);
            }
            let length = state.fields.len();
            let n = ParsingUtils::splitIntoWithCondense(line, &mut parts[..length], '\t', true)
                .map_err(Error::bounds)?;
            if n == length {
                // Only a diagnostic or an incomplete split needs the old
                // columns. Save a whole line with one copy.
                state.last.batch = None;
                state.last.text.clear();
                state.last.text.push_str(line);
            } else {
                let ParserState { last, fields, .. } = &mut *state;
                last.split_into(fields);
                for (field, text) in fields.iter_mut().zip(&parts[..n]) {
                    field.clear();
                    field.push_str(text);
                }
            }
            let expected = if header.hasGenotypingData() { 9 } else { 8 };
            if n != expected {
                return Err(TribbleException::new(format!("Line {}: there aren't enough columns for line {line} (we expected 9 tokens, and saw {n} )",state.line)).into());
            }
            state.line = state.line.wrapping_add(1);
            // Records on one contig share its name.
            let contig = match &state.contig {
                Some(last) if &**last == parts[0] => Arc::clone(last),
                _ => Arc::clone(state.contig.insert(parts[0].into())),
            };
            (length, state.line, contig)
        };
        self.record(
            header,
            &parts,
            line_no,
            contig,
            include_genotypes && n > Self::NUM_STANDARD_FIELDS,
            None,
        )
    }

    // Equivalence: EQH-VCF-AHEAD
    pub(super) fn can_decode_ahead(&self) -> bool {
        self.header.as_ref().is_some_and(|header| {
            // Bound the expansion of short genotype columns into calls.
            header.getNGenotypeSamples() <= 8 && header.samplesWereAlreadySorted()
        })
    }

    // Equivalence: EQH-VCF-AHEAD
    pub(super) fn records_ahead(
        &self,
        peeks: bool,
    ) -> Option<Box<dyn RecordsAhead<VariantContext>>> {
        if !self.can_decode_ahead() {
            return None;
        }
        let header = self.header.as_deref()?;
        let columns = if header.hasGenotypingData() { 9 } else { 8 };
        let mut state = self.position();
        // The first line has fixed the number of columns.
        if state.fields.len() != columns {
            return None;
        }
        let decoder = Ahead {
            codec: self.clone(),
            columns,
            line: state.line,
            genotypes: std::mem::take(&mut state.decoded) >= FIRST / 2,
            info: self.info.take_splits() >= FIRST / 2,
        };
        Some(Box::new(LinesAhead::new(Box::new(decoder), peeks)))
    }
    pub(super) fn decode_record(&self, line: &str) -> io::Result<Option<VariantContext>> {
        self.decode_line(line, true).map_err(|error| {
            // Preserve the concrete error so the feature reader can
            // add the input URI at both the first and later records.
            match error.className() {
                "htsjdk.tribble.TribbleException" => {
                    io::Error::other(TribbleException::new(error.to_string()))
                }
                "htsjdk.tribble.TribbleException$InternalCodecException" => {
                    io::Error::other(TribbleException::internalCodecException(error.to_string()))
                }
                _ => io::Error::other(error),
            }
        })
    }
    // Equivalence: EQH-VCF-AHEAD
    fn record(
        &self,
        header: &VCFHeader,
        parts: &[&str; 9],
        line_no: i32,
        contig: Arc<str>,
        include_genotypes: bool,
        own: Option<&mut Own>,
    ) -> Result<Option<VariantContext>, Error> {
        let mut builder = VariantContextBuilder::new();
        builder.shared_names(self.name.clone(), Arc::clone(&contig));
        let pos = parse_int(parts[1]).map_err(|_| {
            Error::malformed(
                line_no,
                format!(
                    "{} is not a valid start position in the VCF format",
                    parts[1]
                ),
            )
        })?;
        builder.start(i64::from(pos));
        match parts[2] {
            "" => {
                return Err(Error::malformed(
                    line_no,
                    "The VCF specification requires a valid ID field",
                ))
            }
            C::EMPTY_ID_FIELD => builder.noID(),
            id => builder.id(id),
        };
        let reference = if parts[3].bytes().all(|b| b.is_ascii_uppercase()) {
            Cow::Borrowed(parts[3])
        } else {
            Cow::Owned(parts[3].to_uppercase())
        };
        builder.log10PError(Self::parseQual(parts[5])?);
        if let Some(mut filters) = parse_filters(parts[6], self.legacy, line_no)? {
            // `new HashSet<>(filters)`
            if filters.len() > 1 {
                filters = JavaHashSet::from_elements(filters).into_iter().collect();
            }
            builder.filters(filters);
        }
        let attributes = self.parse_info(parts[7], line_no)?;
        if own.as_ref().is_some_and(|own| own.info) {
            attributes.split_ahead();
        }
        let ahead = own.is_some();
        let own = own.and_then(|own| own.genotypes.as_mut());
        let stop = if let Some(value) = attributes.get(C::END_KEY) {
            parse_int(&value.to_string()).map_err(|_| {
                Error::malformed(line_no, "the END value in the INFO field is not valid")
            })?
        } else {
            pos.wrapping_add(reference.encode_utf16().count() as i32)
                .wrapping_sub(1)
        };
        builder
            .stop(i64::from(stop))
            .decoded_attributes(attributes, None);
        let alleles: Arc<[Allele]> = Self::parseAlleles(&reference, parts[4], line_no)?.into();
        if include_genotypes {
            if header.samplesWereAlreadySorted() {
                let legacy = self.legacy;
                let state = self.state.clone();
                let ready = own.and_then(|own| {
                    let calls = own.genotypes(legacy, parts[8], &alleles, &contig, pos);
                    Some((own.headers, calls.ok()?))
                });
                let ready = Cell::new(ready);
                let calls = Arc::clone(&alleles);
                // Keep the public lazy state until first access. Decode holds
                // the pending lock and a successful parser runs only once.
                let lazy = LazyGenotypesContext::new(
                    move |raw: &String| {
                        let mut current = state.lock().unwrap_or_else(|e| e.into_inner());
                        current.decoded += 1;
                        match ready.take() {
                            Some((headers, data)) if headers == current.headers => Ok(data),
                            _ => current
                                .genotypes(legacy, raw, &calls, &contig, pos)
                                .map_err(Into::into),
                        }
                    },
                    parts[8].to_owned(),
                    header.getNGenotypeSamples(),
                );
                let mut context = lazy.intoContext();
                if ahead {
                    context.keep_batch_input();
                }
                builder.genotypesNoValidation(context);
            } else {
                // Decode immediately for unsorted headers, including failures.
                // The lookup belongs to the header, even when replacing a header
                // leaves a shorter split buffer from an earlier record.
                let mut state = self.position();
                let (_, calls) =
                    state.genotype_calls(self.legacy, parts[8], &alleles, parts[0], pos)?;
                let (offsets, ordered) = state
                    .lookup
                    .get_or_insert_with(|| sample_lookup(header))
                    .clone();
                let context = GenotypesContext::with_shared_lookup(calls, offsets, ordered);
                builder.genotypesNoValidation(context);
            }
        }
        builder.shared_alleles(Some(alleles));
        let result = if ahead {
            builder.make_ahead()
        } else {
            builder.make()
        };
        result
            .map(Some)
            .map_err(|e| Error::malformed(line_no, e.getMessage().unwrap_or("null")))
    }
    // Equivalence: EQH-INFO-TEXT
    fn parse_info(&self, field: &str, line_no: i32) -> Result<VariantAttributes, Error> {
        if field.is_empty() {
            return Err(Error::malformed(
                line_no,
                "The VCF specification requires a valid (non-zero length) info field",
            ));
        }
        if field == C::EMPTY_INFO_FIELD {
            return Ok(VariantAttributes::new());
        }
        if memchr::memchr2(b'\t', b' ', field.as_bytes()).is_some() {
            return Err(Error::malformed(line_no,format!("The VCF specification does not allow for whitespace in the INFO field. Offending field value was \"{field}\"")));
        }
        let escapes = self.version.is_some_and(|v| v >= Version::VCF4_3);
        let Some(keep) = self.keep_info else {
            return Ok(VariantAttributes::from_info(field, &self.info, escapes));
        };
        let mut kept = String::new();
        for token in field.split(';') {
            let key = token.split_once('=').map_or(token, |(key, _)| key);
            if key == C::END_KEY || keep(key) {
                if !kept.is_empty() {
                    kept.push(';');
                }
                kept.push_str(token);
            }
        }
        if kept.is_empty() {
            return Ok(VariantAttributes::new());
        }
        Ok(VariantAttributes::from_info(&kept, &self.info, escapes))
    }
    pub fn oneAllele(index: &str, alleles: &[Allele]) -> Result<Allele, Error> {
        if index == C::EMPTY_ALLELE {
            return Ok(Allele::NO_CALL);
        }
        let i = parse_int(index).map_err(|_| {
            TribbleException::internalCodecException(format!(
                "The following invalid GT allele index was encountered in the file: {index}"
            ))
        })?;
        if i >= alleles.len() as i32 {
            return Err(TribbleException::internalCodecException(format!(
                "The allele with index {index} is not defined in the REF/ALT columns in the record"
            ))
            .into());
        }
        alleles.get(i as usize).cloned().ok_or_else(|| {
            Error::new(
                "java.lang.IndexOutOfBoundsException",
                format!("Index {i} out of bounds for length {}", alleles.len()),
            )
        })
    }
    pub fn parseGenotypeAlleles(
        gt: &str,
        alleles: &[Allele],
        cache: &mut HashMap<String, Vec<Allele>>,
    ) -> Result<Vec<Allele>, Error> {
        if let Some(value) = cache.get(gt) {
            return Ok(value.clone());
        }
        let value = Self::parse_call(gt, alleles)?;
        cache.insert(gt.to_owned(), value.clone());
        Ok(value)
    }
    fn parse_call(gt: &str, alleles: &[Allele]) -> Result<Vec<Allele>, Error> {
        gt.split(['|', '/', '\\'])
            .filter(|s| !s.is_empty())
            .map(|s| Self::oneAllele(s, alleles))
            .collect()
    }
    pub fn parseQual(value: &str) -> Result<f64, Error> {
        if value == C::MISSING_VALUE_v4 {
            return Ok(VariantContext::NO_LOG10_PERROR);
        }
        let q = match short_number(value) {
            Some(n) => f64::from(n),
            None => VCFUtils::parseVcfDouble(value)?,
        };
        if q < 0.0 && (q - C::MISSING_QUALITY_v3_DOUBLE).abs() < C::VCF_ENCODING_EPSILON {
            return Ok(VariantContext::NO_LOG10_PERROR);
        }
        Ok(q / -10.0)
    }
    pub fn parseAlleles(reference: &str, alts: &str, lineNo: i32) -> Result<Vec<Allele>, Error> {
        Self::check_allele(reference, true, lineNo)?;
        let mut alleles = vec![Allele::create(reference, true)?];
        // String.split(",") discards trailing empty alternatives while the
        // no-comma fast path rejects a completely empty ALT.
        let text = alts.trim_end_matches(',');
        if text.is_empty() && !alts.is_empty() {
            return Ok(alleles);
        }
        for alt in text.split(',') {
            Self::check_allele(alt, false, lineNo)?;
            let allele = Allele::create(alt, false)?;
            if !allele.isNoCall() {
                alleles.push(allele);
            }
        }
        Ok(alleles)
    }
    fn check_allele(allele: &str, is_ref: bool, line: i32) -> Result<(), Error> {
        if allele.is_empty() {
            return Err(Error::malformed(
                line,
                "empty alleles are not permitted in VCF records",
            ));
        }
        if Allele::wouldBeSymbolicAllele(allele.as_bytes()) {
            if is_ref {
                return Err(Error::malformed(
                    line,
                    format!("Symbolic alleles not allowed as reference allele: {allele}"),
                ));
            }
            return Ok(());
        }
        if allele.starts_with([C::DELETION_ALLELE_v3, C::INSERTION_ALLELE_v3]) {
            return Err(Error::malformed(line,"Insertions/Deletions are not supported when reading 3.x VCF's. Please convert your file to VCF4 using VCFTools, available at http://vcftools.sourceforge.net/index.html"));
        }
        if !Allele::acceptableAlleleBases(allele, is_ref) {
            let message = if allele.contains(['[', ']', ':', '.']) {
                "VCF support for complex rearrangements with breakends has not yet been implemented"
                    .into()
            } else {
                format!("unparsable vcf record with allele {allele}")
            };
            return Err(Error::malformed(line, message));
        }
        if is_ref && allele == C::EMPTY_ALLELE {
            return Err(Error::malformed(
                line,
                "The reference allele cannot be missing",
            ));
        }
        Ok(())
    }
    pub fn canDecodeFile(potentialInput: &str, magic: &str) -> bool {
        let Ok(path) = IOUtil::getPath(potentialInput) else {
            return false;
        };
        let mut bytes = vec![0; magic.encode_utf16().count()];
        let mut matches = |r: &mut dyn Read| {
            bytes.fill(0);
            r.read(&mut bytes).is_ok() && bytes == magic.as_bytes()
        };
        if File::open(&path).is_ok_and(|mut f| matches(&mut f)) {
            return true;
        }
        if File::open(&path).is_ok_and(|f| {
            crate::htsjdk::samtools::util::GzipReader::from_read(f, None)
                .is_ok_and(|mut input| matches(&mut input))
        }) {
            return true;
        }
        File::open(&path).is_ok_and(|f| matches(&mut BlockCompressedInputStream::new(f)))
    }
    pub fn createGenotypeMap(
        &self,
        text: &str,
        alleles: &[Allele],
        chr: &str,
        pos: i32,
    ) -> Result<LazyData, Error> {
        let mut state = self.position();
        let (header, calls) = state.genotype_calls(self.legacy, text, alleles, chr, pos)?;
        Ok(LazyData::new(
            calls,
            header.getSampleNamesInOrder().unwrap_or_default().to_vec(),
            header.getSampleNameToOffset().cloned().unwrap_or_default(),
        ))
    }
}
// Equivalence: EQH-VCF-AHEAD
/// The codec during a scan whose lines all have the same number of columns.
struct Ahead {
    codec: AbstractVCFCodec,
    columns: usize,
    /// The number of lines when `genotypes` was decided.
    line: i32,
    /// Most of the last records needed their genotypes.
    genotypes: bool,
    /// Most of the last records needed the entries of INFO. While that is so, the last
    /// record of each job still comes without them, to see whether it goes on.
    info: bool,
}
/// What a job has for itself.
struct Own {
    genotypes: Option<ParserState>,
    info: bool,
}
impl LineDecoder<VariantContext> for Ahead {
    // Equivalence: EQH-VCF-AHEAD
    fn job(&mut self) -> Job<VariantContext> {
        let mut state = self.codec.position();
        let lines = state.line.wrapping_sub(self.line);
        if lines > 0 {
            self.genotypes = 2 * std::mem::take(&mut state.decoded) >= lines as usize;
            self.line = state.line;
        }
        let whole = std::mem::take(&mut state.whole);
        if whole > 0 {
            self.info = 2 * self.codec.info.take_splits() >= whole;
        }
        let genotypes = self.genotypes.then(|| state.for_a_job()).flatten();
        drop(state);
        let codec = self.codec.clone();
        let columns = self.columns;
        let info = self.info;
        let mut own = Own { genotypes, info };
        Box::new(move |lines| {
            let mut contig = Arc::<str>::from("");
            let mut decode = |index: usize| {
                let line = lines.get(index);
                if line.starts_with('#') || line.len() > 8192 {
                    return None;
                }
                let mut parts = [""; 9];
                let columns = &mut parts[..columns];
                let n = ParsingUtils::splitIntoWithCondense(line, columns, '\t', true).ok()?;
                if n != columns.len() {
                    return None;
                }
                // Avoid expanding a dense list of alleles, INFO keys or FORMAT
                // keys into many allocations before the caller needs them.
                if line.len() > 256
                    && memchr::memchr3_iter(b',', b';', b':', line.as_bytes())
                        .nth(128)
                        .is_some()
                {
                    return None;
                }
                if *contig != *parts[0] {
                    contig = parts[0].into();
                }
                own.info = info && index + 1 < lines.len();
                let header = codec.header.as_deref()?;
                let contig = Arc::clone(&contig);
                // The number of the line is only for errors, which come from `decode`.
                let record = codec.record(
                    header,
                    &parts,
                    0,
                    contig,
                    n > AbstractVCFCodec::NUM_STANDARD_FIELDS,
                    Some(&mut own),
                );
                record.ok()?
            };
            let records: Vec<_> = (0..lines.len()).map(&mut decode).collect();
            let kept: Vec<_> = records.iter().flatten().map(VariantContext::keep).collect();
            (records, Box::new(kept) as Kept)
        })
    }
    // Equivalence: EQH-VCF-AHEAD
    fn pass(&self, lines: &Arc<Lines>, index: usize, record: &mut VariantContext) {
        record.accept_record();
        let mut state = self.codec.position();
        state.line = state.line.wrapping_add(1);
        state.last.batch = Some((Arc::clone(lines), index));
        state.contig = Some(record.shared_contig());
        let attributes = record.getCommonInfo().stored_attributes();
        state.whole += usize::from(!attributes.is_split());
    }
    fn decode(&self, line: &str) -> io::Result<Option<VariantContext>> {
        self.codec.decode_record(line)
    }
}
/// The last complete split, until the codec needs its individual fields.
/// A line in a batch supersedes any text left in the reusable buffer.
#[derive(Default)]
struct LastLine {
    text: String,
    batch: Option<(Arc<Lines>, usize)>,
}

impl LastLine {
    fn split_into(&mut self, fields: &mut [String]) {
        let line = match &self.batch {
            Some((lines, index)) => lines.get(*index),
            None if self.text.is_empty() => return,
            None => &self.text,
        };
        let mut parts = [""; 9];
        let n = ParsingUtils::splitIntoWithCondense(line, &mut parts[..fields.len()], '\t', true)
            .expect("previously split line");
        for (field, text) in fields.iter_mut().zip(&parts[..n]) {
            field.clear();
            field.push_str(text);
        }
        self.batch = None;
        self.text.clear();
    }
}

/// `Integer.parseInt`, which takes the decimal digits of every script.
fn parse_int(text: &str) -> Result<i32, String> {
    FormatUtil::new().parseInt(text)
}

fn sample_lookup(header: &VCFHeader) -> SharedLookup {
    let names = header.getSampleNamesInOrder().unwrap_or_default();
    (
        Arc::new(header.getSampleNameToOffset().cloned().unwrap_or_default()),
        Arc::new(names.iter().cloned().map(Some).collect()),
    )
}
fn decode_text(value: &str, version: Option<Version>) -> Cow<'_, str> {
    if version.is_some_and(|v| v >= Version::VCF4_3) {
        VCFPercentEncodedTextTransformer::decodePercentEncodedChars(value)
    } else {
        Cow::Borrowed(value)
    }
}
fn parse_filters(field: &str, legacy: bool, line: i32) -> Result<Option<Vec<String>>, Error> {
    match field {
        C::UNFILTERED => Ok(None),
        C::PASSES_FILTERS_v3 if legacy => Ok(Some(Vec::new())),
        C::PASSES_FILTERS_v4 if !legacy => Ok(Some(Vec::new())),
        C::PASSES_FILTERS_v3 => Err(Error::malformed(
            line,
            "0 is an invalid filter name in vcf4",
        )),
        "" if legacy => Err(Error::malformed(
            line,
            "The VCF specification requires a valid filter status",
        )),
        "" => Err(Error::malformed(
            line,
            "The VCF specification requires a valid filter status: filter was ",
        )),
        _ => {
            let text = field.trim_end_matches(';');
            Ok(Some(if text.is_empty() {
                Vec::new()
            } else {
                text.split(';').map(str::to_owned).collect()
            }))
        }
    }
}

impl ParserState {
    /// What a job needs to decode genotypes. The first ones fix the number of the columns
    /// and the names, so that they change nothing here later.
    fn for_a_job(&self) -> Option<Self> {
        let known = !self.sample_names.is_empty() && self.lookup.is_some();
        (known && self.genotype_slots.is_some()).then(|| Self {
            retained_format: self.retained_format,
            header: self.header.clone(),
            headers: self.headers,
            version: self.version,
            genotype_slots: self.genotype_slots,
            sample_names: Arc::clone(&self.sample_names),
            lookup: self.lookup.clone(),
            ..Self::default()
        })
    }
    fn genotypes(
        &mut self,
        legacy: bool,
        raw: &str,
        alleles: &[Allele],
        chr: &str,
        pos: i32,
    ) -> Result<LazyData, Error> {
        let (header, calls) = self.genotype_calls(legacy, raw, alleles, chr, pos)?;
        let header = Arc::clone(header);
        let lookup = self.lookup.get_or_insert_with(|| sample_lookup(&header));
        Ok(LazyData::withSharedLookup(calls, lookup.clone()))
    }
    fn genotype_calls(
        &mut self,
        legacy: bool,
        raw: &str,
        alleles: &[Allele],
        chr: &str,
        pos: i32,
    ) -> Result<(&Arc<VCFHeader>, Vec<Arc<Genotype>>), Error> {
        let header=self.header.as_ref().ok_or_else(||Error::new("java.lang.NullPointerException","Cannot invoke \"htsjdk.variant.vcf.VCFHeader.getColumnCount()\" because \"this.header\" is null"))?;
        let n = *self
            .genotype_slots
            .get_or_insert_with(|| (header.getColumnCount() - 8) as usize);
        let mut columns = vec![""; n];
        let count = ParsingUtils::splitInto(raw, &mut columns, '\t').map_err(Error::bounds)?;
        if count != n {
            return Err(Error::malformed(self.line,format!("there are {} genotypes while the header requires that {} genotypes be present for all records at {chr}:{pos}",count as i32-1,n as i32-1)));
        }
        let format = *columns
            .first()
            .ok_or_else(|| Error::bounds("Index 0 out of bounds for length 0"))?;
        if self.format.keys.is_empty() || self.format.text != format {
            self.format = FormatColumn {
                text: format.to_owned(),
                keys: ParsingUtils::split(format, ':')
                    .into_iter()
                    .map(Arc::from)
                    .collect(),
            };
        }
        let keys = &self.format.keys;
        let mut calls = Vec::with_capacity(n - 1);
        // Sample names belong to the current header. Calls are valid only for
        // this record's alleles, even when the next record has identical GTs.
        if self.sample_names.is_empty() {
            let names = header.getGenotypeSamples().iter();
            self.sample_names = Arc::new(names.map(|s| Arc::from(s.as_str())).collect());
        }
        let mut cache: FastHashMap<Cow<str>, (Arc<[Allele]>, bool)> = FastHashMap::default();
        let mut template = GenotypeBuilder::new();
        template.maxAttributes(keys.len() as i32 - 1);
        let mut values = Vec::with_capacity(keys.len());
        // The upstream PL override is scoped to the entire record.
        let mut pl_set = false;
        for (offset, raw_sample) in columns.iter().enumerate().skip(1) {
            let sample = self.sample_names.get(offset - 1).ok_or(Error {
                class: "java.util.NoSuchElementException",
                message: None,
            })?;
            values.clear();
            values.extend(raw_sample.split(':'));
            if keys.len() < values.len() {
                self.last.split_into(&mut self.fields);
                if self.fields.is_empty() {
                    return Err(Error::new(
                        "java.lang.NullPointerException",
                        "Cannot load from object array because \"this.parts\" is null",
                    ));
                }
                let part = |i: usize| {
                    self.fields.get(i).ok_or_else(|| {
                        Error::bounds(format!(
                            "Index {i} out of bounds for length {}",
                            self.fields.len()
                        ))
                    })
                };
                return Err(Error::malformed(
                    self.line,
                    format!(
                        "There are too many keys for the sample {sample}, keys = {}, values = {}",
                        part(8)?,
                        part(offset)?
                    ),
                ));
            }
            let mut gb = template.for_sample(Arc::clone(sample));
            let mut gt = None;
            for (i, name) in keys.iter().enumerate() {
                let key = &**name;
                if key == C::GENOTYPE_KEY {
                    gt = Some(i);
                    continue;
                }
                let Some(value) = values.get(i) else {
                    continue;
                };
                let value = &*decode_text(value, self.version);
                if key == C::GENOTYPE_FILTER_KEY {
                    if let Some(filters) = parse_filters(value, legacy, self.line)? {
                        gb.filters(filters);
                    }
                } else if value != C::MISSING_VALUE_v4 {
                    match key {
                        C::GENOTYPE_QUALITY_KEY => {
                            if value == C::MISSING_GENOTYPE_QUALITY_v3 {
                                gb.noGQ();
                            } else if let Some(number) = short_number(value) {
                                gb.GQ(number);
                            } else {
                                let number = VCFUtils::parseVcfDouble(value)?;
                                let floor = number.floor();
                                let rounded = if number - floor >= 0.5 {
                                    floor + 1.0
                                } else {
                                    floor
                                };
                                gb.GQ(rounded as i64 as i32);
                            }
                        }
                        C::GENOTYPE_ALLELE_DEPTHS => {
                            if let Some(v) = decode_ints(value) {
                                gb.AD(v);
                            } else {
                                gb.noAD();
                            }
                        }
                        C::GENOTYPE_PL_KEY => {
                            if let Some(v) = decode_ints(value) {
                                gb.PL(v);
                            } else {
                                gb.noPL();
                            }
                            pl_set = true;
                        }
                        C::GENOTYPE_LIKELIHOODS_KEY => {
                            if !pl_set {
                                if let Some(v) =
                                    GenotypeLikelihoods::fromGLField(value)?.getAsPLs()?
                                {
                                    gb.PL(v);
                                } else {
                                    gb.noPL();
                                }
                            }
                        }
                        C::DEPTH_KEY => {
                            let depth = parse_int(value)
                                .map_err(|e| Error::new("java.lang.NumberFormatException", e))?;
                            gb.DP(depth);
                        }
                        _ => {
                            let retained = self.retained_format;
                            if retained.is_none_or(|wanted| wanted.contains(&key)) {
                                gb.shared_attribute(name, value)?;
                            }
                        }
                    }
                }
            }
            match gt {
                None if self.version.is_some_and(|v| v < Version::VCF4_1) => {
                    return Err(Error::malformed(self.line,"Unable to find the GT field for the record; the GT field is required before VCF4.1"));
                }
                Some(i) if i > 0 => {
                    return Err(Error::malformed(self.line,format!("Saw GT field at position {i}, but it must be at the first position for genotypes when present")));
                }
                Some(_) => {
                    let gt = decode_text(values[0], self.version);
                    let (call, phased) = match cache.get(&gt) {
                        Some((call, phased)) => (Arc::clone(call), *phased),
                        None => {
                            let call = AbstractVCFCodec::parse_call(&gt, alleles)?;
                            let call = Arc::<[Allele]>::from(call);
                            let phased = gt.contains(C::PHASED);
                            cache.insert(gt, (Arc::clone(&call), phased));
                            (call, phased)
                        }
                    };
                    gb.shared_alleles(call);
                    gb.phased(phased);
                }
                None => {}
            }
            if self.retained_format.is_some() {
                gb.phased(false).noGQ().noDP().noAD().noPL().unfiltered();
            }
            calls.push(Arc::new(gb.into_genotype()));
        }
        Ok((header, calls))
    }
}
/// The value of up to nine ASCII digits, which every number format reads alike.
fn short_number(text: &str) -> Option<i32> {
    let digits = (1..=9).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.bytes().fold(0, |n, b| n * 10 + i32::from(b - b'0')))
}
fn decode_ints(value: &str) -> Option<Vec<i32>> {
    value
        .split(',')
        .map(|s| short_number(s).or_else(|| parse_int(s).ok()))
        .collect()
}

/// The two upstream concrete codecs share source types and overloads.
/// Inherent methods expose typed errors. The Tribble adapters preserve
/// the error object in the returned io::Error for downcasting.
macro_rules! codec_traits {
    ($name:ident, $legacy:expr, $magic:ident) => {
        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
        impl std::ops::Deref for $name {
            type Target = super::AbstractVCFCodec;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }
        impl std::ops::DerefMut for $name {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.0
            }
        }
        impl $name {
            pub fn new() -> Self {
                Self(super::AbstractVCFCodec::new($legacy))
            }
            pub fn canDecode(&self, input: &str) -> bool {
                super::AbstractVCFCodec::canDecodeFile(input, Self::$magic)
            }
            pub fn decode(
                &mut self,
                line: &str,
            ) -> Result<
                Option<crate::htsjdk::variant::variantcontext::VariantContext>,
                super::VCFCodecError,
            > {
                self.0.decode(line)
            }
            pub fn decodeLoc(
                &mut self,
                line: &str,
            ) -> Result<
                Option<crate::htsjdk::variant::variantcontext::VariantContext>,
                super::VCFCodecError,
            > {
                self.0.decodeLoc(line)
            }
            pub fn readActualHeader(
                &mut self,
                source: &mut dyn crate::htsjdk::tribble::readers::LineIterator,
            ) -> Result<std::sync::Arc<super::VCFHeader>, super::VCFCodecError> {
                self.0.readActualHeader(source)
            }
        }
        impl crate::htsjdk::tribble::FeatureCodec for $name {
            type Record = crate::htsjdk::variant::variantcontext::VariantContext;
            type Header = std::sync::Arc<super::VCFHeader>;
            type Source<R: std::io::Read> = crate::htsjdk::tribble::readers::LineIteratorImpl<
                crate::htsjdk::tribble::readers::SynchronousLineReader<R>,
            >;
            type IndexableSource<R: std::io::Read> =
                crate::htsjdk::tribble::readers::AsciiLineReaderIterator<R>;
            fn getFeatureType(&self) -> &'static str {
                "htsjdk.variant.variantcontext.VariantContext"
            }
            fn canDecode(&self, path: &str) -> bool {
                self.canDecode(path)
            }
            fn canDecodeAhead(&self) -> bool {
                self.0.can_decode_ahead()
            }
            fn recordsAhead(
                &self,
                peeks: bool,
            ) -> Option<Box<dyn crate::htsjdk::tribble::lines_ahead::RecordsAhead<Self::Record>>>
            {
                self.0.records_ahead(peeks)
            }
            fn getTabixFormat(
                &self,
            ) -> Result<
                crate::htsjdk::tribble::index::tabix::TabixFormat,
                crate::htsjdk::tribble::TribbleException,
            > {
                Ok(self.0.getTabixFormat())
            }
        }
        impl crate::htsjdk::tribble::AsciiFeatureCodec for $name {
            fn decodeLine(&mut self, line: &str) -> std::io::Result<Option<Self::Record>> {
                self.0.decode_record(line)
            }
            fn readActualHeader(
                &mut self,
                source: &mut dyn crate::htsjdk::tribble::readers::LineIterator,
            ) -> std::io::Result<Option<Self::Header>> {
                self.0.read_header(source, std::io::Error::other).map(Some)
            }
        }
        impl crate::htsjdk::tribble::NameAwareCodec for $name {
            fn getName(&self) -> Option<&str> {
                self.0.getName()
            }
            fn setName(&mut self, name: Option<&str>) {
                self.0.setName(name)
            }
        }
    };
}
pub(super) use codec_traits;
