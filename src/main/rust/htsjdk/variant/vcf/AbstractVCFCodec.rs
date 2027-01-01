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
    VCFFormatHeaderLine, VCFHeader, VCFHeaderLine, VCFHeaderLineError, VCFHeaderLineType,
    VCFHeaderVersion as Version, VCFInfoHeaderLine, VCFMetaHeaderLine, VCFMetadataLine as Line,
    VCFPedigreeHeaderLine, VCFPercentEncodedTextTransformer, VCFSampleHeaderLine,
    VCFStandardHeaderLines, VCFUtils, VCFUtilsError, HEADER_FIELDS,
};
use crate::htsjdk::{
    samtools::{
        util::{BlockCompressedInputStream, FormatUtil, GzipInput, IOUtil, TupleElement},
        Defaults,
    },
    tribble::{
        index::tabix::TabixFormat, readers::LineIterator, util::ParsingUtils, TribbleException,
    },
    variant::variantcontext::{
        Allele, AlleleError, Genotype, GenotypeBuilder, GenotypeError, GenotypeLikelihoods,
        GenotypeLikelihoodsError, GenotypesContext, GenotypesContextError, LazyData,
        VariantAttribute as Value, VariantAttributes, VariantContext, VariantContextBuilder,
        VariantContextError,
    },
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt,
    fs::File,
    io::{self, Read},
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VCFCodecError {
    class: String,
    message: Option<String>,
}
use VCFCodecError as Error;
impl Error {
    pub(super) fn new(class: &str, message: impl Into<String>) -> Self {
        Self {
            class: class.into(),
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
    pub fn className(&self) -> &str {
        &self.class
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
            class: e.getClassName().into(),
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
            class: e.className().into(),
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

type SharedFilters = Arc<Mutex<Vec<String>>>;

/// Live view of a codec's filter list. The first parsed list is mutable.
/// VCF 3 returns copies on a cache hit. VCF 4 returns a read-only view
/// that observes subsequent changes through the original list.
#[derive(Clone, Debug)]
pub struct VCFFilterList {
    // None is the immutable empty list returned for VCF 4 PASS.
    storage: Option<SharedFilters>,
    writable: bool,
    array_list: bool,
}

impl VCFFilterList {
    fn mutable(values: Vec<String>, array_list: bool) -> Self {
        Self {
            storage: Some(Arc::new(Mutex::new(values))),
            writable: true,
            array_list,
        }
    }

    pub fn snapshot(&self) -> Vec<String> {
        self.storage.as_ref().map_or_else(Vec::new, |list| {
            list.lock().unwrap_or_else(|err| err.into_inner()).clone()
        })
    }

    /// Java reference identity, distinct from equality of contents.
    pub fn isSameList(&self, other: &Self) -> bool {
        match (&self.storage, &other.storage) {
            (None, None) => true,
            (Some(a), Some(b)) => self.writable == other.writable && Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn write(&self) -> Result<MutexGuard<'_, Vec<String>>, Error> {
        if let Some(list) = self.storage.as_ref().filter(|_| self.writable) {
            return Ok(list.lock().unwrap_or_else(|err| err.into_inner()));
        }
        Err(Error {
            class: "java.lang.UnsupportedOperationException".into(),
            message: None,
        })
    }

    pub fn add(&self, value: impl Into<String>) -> Result<bool, Error> {
        let value = value.into();
        self.write()?.push(value);
        Ok(true)
    }

    pub fn set(&self, index: i32, value: impl Into<String>) -> Result<String, Error> {
        let value = value.into();
        let mut list = self.write()?;
        let size = list.len();
        let item = list
            .get_mut(index as usize)
            .ok_or_else(|| self.bad_index(index, size))?;
        Ok(std::mem::replace(item, value))
    }

    fn bad_index(&self, index: i32, size: usize) -> Error {
        let msg = if self.array_list {
            format!("Index {index} out of bounds for length {size}")
        } else {
            format!("Index: {index}, Size: {size}")
        };
        Error::new("java.lang.IndexOutOfBoundsException", msg)
    }
    pub fn removeAt(&self, index: i32) -> Result<String, Error> {
        let mut list = self.write()?;
        if index as usize >= list.len() {
            return Err(self.bad_index(index, list.len()));
        }
        Ok(list.remove(index as usize))
    }
    pub fn clear(&self) -> Result<(), Error> {
        // Collections.emptyList().clear() is a no-op. The unmodifiable
        // cache wrapper rejects clear even when its backing list is empty.
        if self.storage.is_some() {
            self.write()?.clear();
        }
        Ok(())
    }
}

#[derive(Default)]
struct FilterCache(HashMap<String, VCFFilterList>);

impl FilterCache {
    fn insert(&mut self, field: &str, legacy: bool) -> &VCFFilterList {
        let text = field.trim_end_matches(';');
        let values = if text.is_empty() {
            Vec::new()
        } else {
            text.split(';').map(str::to_owned).collect()
        };
        self.0
            .entry(field.to_owned())
            .or_insert_with(|| VCFFilterList::mutable(values, legacy))
    }

    fn snapshot(&mut self, field: &str, legacy: bool) -> Vec<String> {
        if let Some(list) = self.0.get(field) {
            return list.snapshot();
        }
        self.insert(field, legacy).snapshot()
    }

    fn view(&mut self, field: &str, legacy: bool) -> VCFFilterList {
        let Some(list) = self.0.get(field) else {
            return self.insert(field, legacy).clone();
        };
        if legacy {
            VCFFilterList::mutable(list.snapshot(), true)
        } else {
            VCFFilterList {
                storage: list.storage.clone(),
                writable: false,
                array_list: false,
            }
        }
    }
}

struct SampleLookup {
    offsets: Arc<HashMap<String, i32>>,
    ordered: Arc<Vec<Option<String>>>,
}

#[derive(Default)]
struct ParserState {
    last_contig: Option<Arc<str>>,
    // Bounded by both the number of entries and the input token length.
    table_maps: HashMap<Arc<str>, Arc<OnceLock<String>>>,
    // A direct lookup can avoid hashing a long repeated INFO token. Length
    // only chooses a candidate. Confirm the entire string on every hit.
    table_front: Vec<[Option<(Arc<str>, Arc<OnceLock<String>>)>; 2]>,
    // Last unrecognized multi-sample INFO token in each length bucket.
    table_candidates: Vec<String>,
    // Only private, fixed-column readers use this single-token cache.
    // Keep the parsed value itself, including the sign bit of zero.
    last_site_quality: Option<(String, f64)>,
    filters: FilterCache,
    // Per-codec interning retains the same immutable string across
    // successive records and header changes, without global state.
    strings: HashSet<Arc<str>>,
    header: Option<Arc<VCFHeader>>,
    version: Option<Version>,
    line: i32,
    // The Java codec allocates each split buffer on first use and keeps
    // its original length, including across calls to setVCFHeader.
    fields: Vec<String>,
    genotype_slots: Option<usize>,
    // Scratch space only. Neither AD nor PL refers back into this vector.
    integer_scratch: Vec<i32>,
    // Keep unphased alleles and selected extended FORMAT annotations.
    // Header interpretation, value decoding and primary field validation
    // follow the ordinary path even when the caller discards their results.
    retained_format: Option<&'static [&'static str]>,
    sample_names: Vec<Arc<str>>,
    lookup: Option<SampleLookup>,
}

pub struct AbstractVCFCodec {
    legacy: bool,
    has_info_flags: bool,
    keep_info: Option<fn(&str) -> bool>,
    site_columns: bool,
    fixed_table: bool,
    share_table_info: bool,
    table_info: Option<Arc<[String]>>,
    header: Option<Arc<VCFHeader>>,
    version: Option<Version>,
    state: Arc<Mutex<ParserState>>,
    name: Option<String>,
    modify: bool,
    remap: Option<String>,
    optimistic: bool,
}

impl AbstractVCFCodec {
    pub const MAX_ALLELE_SIZE_BEFORE_WARNING: i32 = 1 << 20;
    pub const NUM_STANDARD_FIELDS: usize = 8;
    pub(super) fn new(legacy: bool) -> Self {
        Self {
            legacy,
            has_info_flags: true,
            keep_info: None,
            site_columns: false,
            fixed_table: false,
            share_table_info: false,
            table_info: None,
            header: None,
            version: None,
            state: Arc::default(),
            name: Some("Unknown".into()),
            modify: true,
            remap: None,
            optimistic: Defaults::OPTIMISTIC_VCF_4_4,
        }
    }
    pub(super) fn retain_table_info(&mut self, keys: &[String]) {
        // The table may still consume all genotypes even if every site key
        // is a fixed column. This flag never suppresses genotype decoding.
        self.fixed_table = keys.iter().all(|key| matches!(
            key.as_str(), "CHROM" | "POS" | "ID" | "REF" | "ALT" | "QUAL" | "FILTER"
        ));
        self.table_info = Some(Arc::from(keys));
    }
    pub(super) fn share_table_info(&mut self) {
        self.share_table_info = true;
    }
    pub(super) fn retain_site_columns(&mut self) {
        self.site_columns = true;
    }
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
        self.name = name.into().map(str::to_owned);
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
        // Only flag fields suppress an explicit zero. Cache this property
        // of the final repaired header, after all fallible transition checks.
        self.has_info_flags = header
            .getInfoHeaderLines()
            .iter()
            .any(|line| line.getType() == VCFHeaderLineType::Flag);
        self.header = Some(header.clone());
        self.version = Some(newVersion);
        let mut state = self.position();
        state.table_maps.clear();
        state.table_front.clear();
        state.table_candidates.clear();
        state.sample_names.clear();
        state.lookup = None;
        state.header = Some(header.clone());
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
            // Java skips one UTF-16 unit after the recognized ASCII prefix,
            // even if it is not '='. Keep ordinary lines allocation-free.
            let after = |prefix: &str| {
                let begin = prefix.len() + 1;
                if let Some(value) = line.get(begin..) {
                    return Ok(Cow::Borrowed(value));
                }
                let mut suffix = line[prefix.len()..].chars();
                match suffix.next() {
                    None => Err(Error::new(
                        "java.lang.StringIndexOutOfBoundsException",
                        format!("begin {begin}, end {}, length {}", line.len(), line.len()),
                    )),
                    Some(c) if c.len_utf16() == 1 => Ok(Cow::Borrowed(suffix.as_str())),
                    // Java leaves an unpaired low surrogate. Preserve its
                    // position using the replacement byte emitted by the JVM.
                    Some(_) => Ok(Cow::Owned(format!("?{}", suffix.as_str()))),
                }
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

    pub fn getCachedString(&self, text: &str) -> Arc<str> {
        self.position().cached_string(text)
    }
    pub fn parseFilters(&self, field: &str) -> Result<Option<Vec<String>>, Error> {
        let mut state = self.position();
        parse_filters(
            field,
            self.legacy,
            state.line,
            |v| state.filters.snapshot(v, self.legacy),
            Vec::new,
        )
    }

    /// Use the live result to retain Java list identity and mutation semantics.
    /// The existing parseFilters method returns an owned snapshot.
    pub fn parseFiltersView(&self, field: &str) -> Result<Option<VCFFilterList>, Error> {
        let mut state = self.position();
        parse_filters(
            field,
            self.legacy,
            state.line,
            |v| state.filters.view(v, self.legacy),
            || {
                if self.legacy {
                    VCFFilterList::mutable(Vec::new(), true)
                } else {
                    VCFFilterList {
                        storage: None,
                        writable: false,
                        array_list: false,
                    }
                }
            },
        )
    }
    pub fn decode(&mut self, line: &str) -> Result<Option<VariantContext>, Error> {
        self.decode_line(line, true)
    }
    pub fn decodeLoc(&mut self, line: &str) -> Result<Option<VariantContext>, Error> {
        self.decode_line(line, false)
    }
    pub(super) fn advanceValidatedReference(&self) {
        let mut state = self.position();
        state.line = state.line.wrapping_add(1);
    }
    // A text block used directly by an encoder still advances this parser.
    // Deferred genotype diagnostics refer to the most recent split fields.
    pub(super) fn observeEncodedBlock(&mut self, line: &str) -> bool {
        // VCFStreamCodec has a fixed, sorted single-sample header. Only
        // already-deferred genotypes can observe these fields. The next
        // parsed record replaces all nine before creating a new lazy parser.
        if let Some(lock) = Arc::get_mut(&mut self.state) {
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
        for (field, text) in state.fields.iter_mut().zip(line.splitn(9, '\t')) {
            field.clear();
            field.push_str(text);
        }
        state.line = state.line.wrapping_add(1);
        true
    }
    // Keep the same nine-column split as ParsingUtils, including the
    // single leading delimiter rule and the untouched tail. Search the
    // short fixed fields at the current cursor, then use memchr for
    // longer tokens and INFO. Tabs are always UTF-8 boundaries.
    #[inline]
    fn splitTable<'a>(line: &'a str, parts: &mut [&'a str]) -> usize {
        let line = match line.strip_prefix('\t') {
            Some("") => return 0,
            Some(rest) => rest,
            None => line,
        };
        let last = parts.len() - 1;
        let mut start = 0usize;
        let bytes = line.as_bytes();
        for (i, slot) in parts[..last].iter_mut().enumerate() {
            let mut end = start;
            if i != 7 {
                let limit = start.saturating_add(12).min(bytes.len());
                while end < limit && bytes[end] != b'\t' { end += 1; }
            }
            if bytes.get(end) != Some(&b'\t') {
                let Some(offset) = memchr::memchr(b'\t', &bytes[end..]) else {
                    *slot = &line[start..];
                    return i + 1;
                };
                end += offset;
            }
            *slot = &line[start..end];
            start = end + 1;
        }
        parts[last] = &line[start..];
        last + 1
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
        let (n, line_no, contig, cached_quality, first_quality, shared) = {
            let mut state = self.position();
            if state.fields.is_empty() {
                state
                    .fields
                    .resize_with(header.getColumnCount().min(9) as usize, String::new);
            }
            let length = state.fields.len();
            let n = if matches!(length, 8 | 9)
                && (self.site_columns || self.fixed_table || self.share_table_info)
            {
                Self::splitTable(line, &mut parts[..length])
            } else {
                ParsingUtils::splitIntoWithCondense(line, &mut parts[..length], '\t', true)
                    .map_err(Error::bounds)?
            };
            // A fixed, sorted header defers genotype validation until use.
            // Site-only consumers never request it. No materialized or pending
            // genotype can observe the parser fields on this codec.
            if !self.site_columns || !header.samplesWereAlreadySorted() {
                // A private, one-sample table reader needs only positions
                // 8 and 1 for a deferred excess-value diagnostic. Keep both
                // current, including during lookahead over a later record.
                let single = (self.share_table_info || self.fixed_table)
                    && n == 9 && header.getNGenotypeSamples() == 1
                    && header.samplesWereAlreadySorted()
                    && state.genotype_slots.is_none_or(|slots| slots == 2);
                if single {
                    for i in [1, 8] {
                        state.fields[i].clear();
                        state.fields[i].push_str(parts[i]);
                    }
                } else {
                    for (field, text) in state.fields.iter_mut().zip(&parts[..n]) {
                        field.clear();
                        field.push_str(text);
                    }
                }
            }
            let expected = if header.hasGenotypingData() { 9 } else { 8 };
            if n != expected {
                return Err(TribbleException::new(format!("Line {}: there aren't enough columns for line {line} (we expected 9 tokens, and saw {n} )",state.line)).into());
            }
            state.line = state.line.wrapping_add(1);
            let cached = state.last_site_quality.as_ref()
                .filter(|(token, _)| token == parts[5])
                .map(|(_, result)| *result);
            let cells = if self.share_table_info {
                let short = header.getNGenotypeSamples() <= 1;
                let cohort_default = !short && !self.site_columns && self.table_info.is_none();
                state.table_slot(parts[7], short, cohort_default)
            } else {
                None
            };
            let table = self.site_columns || self.fixed_table || self.share_table_info;
            let contig = if let Some(last) = state.last_contig.as_ref().filter(|s| table && &***s == parts[0]) {
                Arc::clone(last)
            } else {
                let contig = state.cached_string(parts[0]);
                if table { state.last_contig = Some(Arc::clone(&contig)); }
                contig
            };
            (length, state.line, contig, cached, state.last_site_quality.is_none(), cells)
        };
        let pos = parse_integer(parts[1]).map_err(|_| {
            Error::malformed(
                line_no,
                format!(
                    "{} is not a valid start position in the VCF format",
                    parts[1]
                ),
            )
        })?;
        // Keep the one-entry cache private to the projection and only fill
        // it after successful parsing. Validate ID before consuming QUAL.
        let quality = || -> Result<f64, Error> {
            match cached_quality {
                Some(value) => Ok(value),
                None => {
                    // Populate the one-entry cache on the first row so
                    // constant columns need only a text comparison. Later
                    // digit-led decimals use the same f64 parser as FormatUtil
                    // and cannot denote negative missing quality. Avoid
                    // another codec lock for those varying values. All other
                    // spellings still use the complete compatibility parser.
                    let raw = parts[5];
                    if !first_quality && raw.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                        if let Ok(q) = raw.parse::<f64>() {
                            return Ok(q / -10.0);
                        }
                    }
                    let value = Self::parseQual(raw)?;
                    if parts[5].len() <= 32 {
                        let mut state = self.position();
                        let pair = state.last_site_quality.get_or_insert_with(Default::default);
                        pair.0.clear();
                        pair.0.push_str(parts[5]);
                        pair.1 = value;
                    }
                    Ok(value)
                }
            }
        };
        // A cached INFO suffix or a fixed selection can share the
        // checked, passing-site projection. Samples remain deferred unless
        // the traversal explicitly requested site columns only.
        let base_index = |s: &str| match s {
            "A" => 0, "C" => 1, "G" => 2, "T" => 3, "N" => 4, _ => 5,
        };
        let canonical = |s: &str| !s.is_empty()
            && s.bytes().all(|b| matches!(b, b'A' | b'C' | b'G' | b'T' | b'N'));
        let rendered = shared.as_ref().is_some_and(|slot| slot.get().is_some());
        let candidate = (self.site_columns || self.fixed_table || rendered)
            && (!self.share_table_info || rendered)
            && !self.legacy && header.samplesWereAlreadySorted()
            && pos > 0 && !parts[2].is_empty() && matches!(parts[6], "PASS" | ".");
        // A single unsigned END assignment has no escaped delimiters,
        // duplicate keys or flag semantics. Keep the original text as an
        // attribute and the parsed integer as the interval endpoint. Every
        // other END spelling still needs the full parser and validation.
        let explicit_end = if candidate && base_index(parts[3]) < 5
            && parts[4] == Allele::NON_REF_STRING
        {
            parts[7].strip_prefix("END=").and_then(|raw| {
                if !raw.as_bytes().first()?.is_ascii_digit() { return None; }
                let end = raw.parse::<i32>().ok()?;
                (end >= pos).then_some((raw, end))
            })
        } else { None };
        // For two canonical, distinct sequences the span is the ASCII
        // reference length. All unsupported combinations use the builder.
        // A single finder works across rows. Long INFO fields would
        // otherwise rebuild the same substring search plan each time.
        static END: OnceLock<memchr::memmem::Finder<'static>> = OnceLock::new();
        let ordinary = candidate && explicit_end.is_none()
            && parts[3] != parts[4] && canonical(parts[3]) && canonical(parts[4])
            && parts[3].len() - 1 <= (i32::MAX - pos) as usize
            && (rendered || (!parts[7].is_empty()
                && END.get_or_init(|| memchr::memmem::Finder::new(C::END_KEY.as_bytes()))
                    .find(parts[7].as_bytes()).is_none()
                && memchr::memchr2(b' ', b'\t', parts[7].as_bytes()).is_none()));
        if ordinary || explicit_end.is_some() {
            let quality = quality()?;
            // Canonical one-byte alleles use immutable singleton storage.
            // Reuse the ordered pair without caching any record metadata.
            static PAIRS: [OnceLock<Arc<[Allele]>>; 25] = [const { OnceLock::new() }; 25];
            static SYMBOLIC: [OnceLock<Arc<[Allele]>>; 5] = [const { OnceLock::new() }; 5];
            let pair = if explicit_end.is_some() {
                let slot = &SYMBOLIC[base_index(parts[3])];
                if let Some(pair) = slot.get() {
                    Arc::clone(pair)
                } else {
                    let pair: Arc<[Allele]> = Arc::from([
                        Allele::create(parts[3], true)?, Allele::NON_REF_ALLELE,
                    ]);
                    let _ = slot.set(Arc::clone(&pair));
                    pair
                }
            } else if parts[3].len() == 1 && parts[4].len() == 1 {
                let slot = &PAIRS[base_index(parts[3]) * 5 + base_index(parts[4])];
                if let Some(pair) = slot.get() {
                    Arc::clone(pair)
                } else {
                    let pair: Arc<[Allele]> = Arc::from([
                        Allele::create(parts[3], true)?, Allele::create(parts[4], false)?,
                    ]);
                    let _ = slot.set(Arc::clone(&pair));
                    pair
                }
            } else {
                Arc::from(Self::parseAlleles(parts[3], parts[4], line_no)?)
            };
            let genotypes = (n > Self::NUM_STANDARD_FIELDS && include_genotypes && !self.site_columns)
                .then(|| self.deferred_table_calls(header, parts[8], Arc::clone(&pair), Arc::clone(&contig), pos));
            // An explicit fixed-column projection never selects INFO/END,
            // even when FORMAT values are requested. Keep the validated
            // endpoint for interval tests without allocating an unused map.
            // The default, wildcard and INFO projections retain attributes.
            let retain_info = self.share_table_info || if self.site_columns {
                self.table_info.is_some()
            } else {
                !self.fixed_table
            };
            return VariantContext::projected_columns(
                self.getName(), contig, pos, parts[2], quality, pair, genotypes,
                parts[6] == "PASS", explicit_end, retain_info,
            )
                .map(|mut record| {
                    record.table_info = shared;
                    Some(record)
                })
                .map_err(|e| Error::malformed(line_no, e.getMessage().unwrap_or("null")));
        }
        let mut builder = VariantContextBuilder::new();
        builder
            .source(self.getName())
            .shared_chr(Arc::clone(&contig));
        builder.start(i64::from(pos));
        match parts[2] {
            "" => {
                return Err(Error::malformed(
                    line_no,
                    "The VCF specification requires a valid ID field",
                ))
            }
            // The fresh builder already contains the canonical missing ID.
            C::EMPTY_ID_FIELD => &mut builder,
            id => builder.id(id),
        };
        let uppercase;
        let reference = match parts[3] {
            "A" | "C" | "G" | "T" | "N" => parts[3],
            other => {
                uppercase = other.to_uppercase();
                &uppercase
            }
        };
        builder.log10PError(if self.share_table_info || self.fixed_table {
            quality()?
        } else {
            Self::parseQual(parts[5])?
        });
        if let Some(mut filters) = parse_filters(
            parts[6],
            self.legacy,
            line_no,
            |s| self.position().filters.snapshot(s, self.legacy),
            Vec::new,
        )? {
            // new HashSet<>(filters) exposes the order of its hash buckets.
            let capacity = (filters.len().saturating_mul(4) / 3 + 1)
                .next_power_of_two()
                .max(16);
            filters.sort_by_key(|s| {
                let hash = s.javaHashCode() as u32;
                ((hash ^ (hash >> 16)) as usize) & (capacity - 1)
            });
            builder.filters(filters);
        }
        // END keys cannot be cached. An empty reservation, including
        // one created by the previous row during lookahead, always parses.
        let (attributes, info_keys) = if rendered {
            (VariantAttributes::new(), Vec::new())
        } else {
            self.parse_info(parts[7], line_no, header)?
        };
        let stop = if let Some(value) = attributes.get(C::END_KEY) {
            let parsed = match value {
                Value::String(text) => parse_integer(text),
                other => parse_integer(&other.to_string()),
            };
            parsed.map_err(|_| {
                Error::malformed(line_no, "the END value in the INFO field is not valid")
            })?
        } else {
            pos.wrapping_add(reference.encode_utf16().count() as i32)
                .wrapping_sub(1)
        };
        builder
            .stop(i64::from(stop))
            .decoded_attributes(attributes, info_keys, 16);
        let alleles: Arc<[Allele]> = Self::parseAlleles(reference, parts[4], line_no)?.into();
        if n > Self::NUM_STANDARD_FIELDS && include_genotypes
            && !(self.site_columns && header.samplesWereAlreadySorted())
        {
            if header.samplesWereAlreadySorted() {
                let lazy = self.deferred_table_calls(header, parts[8], Arc::clone(&alleles), contig, pos);
                builder.genotypesNoValidation(lazy);
            } else {
                // Decode immediately for unsorted headers, including failures.
                // The lookup belongs to the header, even when replacing a header
                // leaves a shorter split buffer from an earlier record.
                let mut state = self.position();
                let (_, calls) =
                    state.genotype_calls(self.legacy, parts[8], &alleles, parts[0], pos)?;
                let lookup = state.sample_lookup();
                let context = GenotypesContext::with_shared_lookup(
                    calls,
                    Arc::clone(&lookup.offsets),
                    Arc::clone(&lookup.ordered),
                );
                builder.genotypesNoValidation(context);
            }
        }
        builder.shared_alleles(alleles);
        // The row builder is local to this decode. Transfer its INFO map
        // and ordered keys without cloning all scalar and list values.
        let mut record = builder
            .makeOwned()
            .map_err(|e| Error::malformed(line_no, e.getMessage().unwrap_or("null")))?;
        record.table_info = shared;
        Ok(Some(record))
    }
    // The fixed-column and ordinary paths must share both the lookahead
    // state and error ordering. A borrowed row may still resolve lazily.
    fn deferred_table_calls(
        &self,
        header: &VCFHeader,
        raw: &str,
        calls: impl AsRef<[Allele]> + Send + 'static,
        contig: Arc<str>,
        pos: i32,
    ) -> GenotypesContext {
        let legacy = self.legacy;
        let state = self.state.clone();
        GenotypesContext::deferred_with_current_lookup(
            raw.to_owned(),
            header.getNGenotypeSamples(),
            move |raw: &String| {
                let mut current = state.lock().unwrap_or_else(|e| e.into_inner());
                // setVCFHeader may have replaced the header since the
                // record was read. Resolve both tables under this lock.
                let (_, items) =
                    current.genotype_calls(legacy, raw, calls.as_ref(), &contig, pos)?;
                let lookup = current.sample_lookup();
                Ok((
                    items,
                    Arc::clone(&lookup.offsets),
                    Arc::clone(&lookup.ordered),
                ))
            },
        )
    }
    fn parse_info(
        &self,
        field: &str,
        line_no: i32,
        header: &VCFHeader,
    ) -> Result<(VariantAttributes, Vec<String>), Error> {
        if field.is_empty() {
            return Err(Error::malformed(
                line_no,
                "The VCF specification requires a valid (non-zero length) info field",
            ));
        }
        if field == C::EMPTY_INFO_FIELD {
            return Ok((VariantAttributes::new(), Vec::new()));
        }
        if memchr::memchr2(b'\t', b' ', field.as_bytes()).is_some() {
            return Err(Error::malformed(line_no,format!("The VCF specification does not allow for whitespace in the INFO field. Offending field value was \"{field}\"")));
        }
        // No user INFO keys are needed by a columns-only consumer. Keep
        // the full decoder when END might be present. The empty-field and
        // whitespace checks above are mandatory, even for discarded INFO.
        if self.site_columns && !self.share_table_info && !field.contains(C::END_KEY) {
            return Ok((VariantAttributes::new(), Vec::new()));
        }
        // Count source tokens before decoding. Duplicate keys and omitted
        // flags can overestimate the count, so bound only the reservation.
        // Java bucket ordering still uses the final number of unique keys.
        let capacity = if let Some(keys) = &self.table_info {
            keys.len() + 1
        } else if self.keep_info.is_some() {
            16
        } else {
            (1 + memchr::memchr_iter(b';', field.as_bytes()).count()).min(256)
        };
        let mut map = VariantAttributes::with_capacity(capacity);
        let mut keys = Vec::with_capacity(capacity);
        let mut spare = VariantContext::takeInfoTextBuffers(capacity);
        let mut copy = |s: &str| {
            let Some(mut buffer) = spare.pop() else {
                return s.to_owned();
            };
            debug_assert!(buffer.is_empty());
            buffer.push_str(s);
            buffer
        };
        for token in field.split(';') {
            let assignment = token.split_once('=');
            if let Some(keys) = &self.table_info {
                // END determines overlap and must remain visible even when
                // the table does not print it. Validate the entire INFO field
                // before discarding any unrequested attributes.
                let key = assignment.map_or(token, |(key, _)| key);
                if key != C::END_KEY && !keys.iter().any(|field| {
                    field == key || (self.share_table_info
                        && field.strip_suffix('*').is_some_and(|prefix| key.starts_with(prefix)))
                }) {
                    continue;
                }
            }
            if let Some(keep) = self.keep_info {
                // Field-level syntax has been checked above. END affects
                // both interval selection and stop-coordinate validation.
                let key = assignment.map_or(token, |(key, _)| key);
                if key != C::END_KEY && !keep(key) {
                    continue;
                }
            }
            let (key, value) = if let Some((key, raw)) = assignment {
                let value = if raw.contains(',') {
                    Value::List(
                        raw.split(',')
                            .map(|s| Value::String(decode_text(s, self.version).into_owned()))
                            .collect(),
                    )
                } else {
                    let text = match decode_text(raw, self.version) {
                        Cow::Borrowed(s) => copy(s),
                        Cow::Owned(s) => s,
                    };
                    if self.has_info_flags
                        && text == "0"
                        && header
                            .getInfoHeaderLine(key)
                            .is_some_and(|x| x.getType() == VCFHeaderLineType::Flag)
                    {
                        continue;
                    }
                    Value::String(if text.is_empty() {
                        C::MISSING_VALUE_v4.into()
                    } else {
                        text
                    })
                };
                (key, value)
            } else {
                let non_flag = header
                    .getInfoHeaderLine(token)
                    .is_some_and(|x| x.getType() != VCFHeaderLineType::Flag);
                (
                    token,
                    if non_flag {
                        Value::String(C::MISSING_VALUE_v4.into())
                    } else {
                        Value::Boolean(true)
                    },
                )
            };
            if map.insert(copy(key), value).is_none() {
                keys.push(copy(key));
            }
        }
        Ok((map, keys))
    }
    pub fn oneAllele(index: &str, alleles: &[Allele]) -> Result<Allele, Error> {
        if index == C::EMPTY_ALLELE {
            return Ok(Allele::NO_CALL);
        }
        let i = parse_integer(index).map_err(|_| {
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
        let q = VCFUtils::parseVcfDouble(value)?;
        if q < 0.0 && (q - C::MISSING_QUALITY_v3_DOUBLE).abs() < C::VCF_ENCODING_EPSILON {
            return Ok(VariantContext::NO_LOG10_PERROR);
        }
        Ok(q / -10.0)
    }
    pub fn parseAlleles(reference: &str, alts: &str, lineNo: i32) -> Result<Vec<Allele>, Error> {
        Self::check_allele(reference, true, lineNo)?;
        let mut alleles = Vec::with_capacity(2);
        alleles.push(Allele::create(reference, true)?);
        // String.split(",") discards trailing empty alternatives while the
        // no-comma fast path rejects a completely empty ALT.
        let text = alts.trim_end_matches(',');
        if text.is_empty() && !alts.is_empty() {
            return Ok(alleles);
        }
        for alt in text.split(',') {
            Self::check_allele(alt, false, lineNo)?;
            let allele = if alt == Allele::NON_REF_STRING {
                Allele::NON_REF_ALLELE
            } else {
                Allele::create(alt, false)?
            };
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
        let Ok(plain) = File::open(&path) else {
            return false;
        };
        if Self::isVCFStream(plain, magic) {
            return true;
        }
        // A malformed GZIP header fails during construction. Only a
        // successfully constructed stream can fall through to BGZF.
        let Ok(gzip) = File::open(&path).and_then(GzipInput::for_probe) else {
            return false;
        };
        Self::isVCFStream(gzip, magic)
            || File::open(path)
                .is_ok_and(|f| Self::isVCFStream(BlockCompressedInputStream::new(f), magic))
    }

    fn isVCFStream(mut stream: impl Read, magic: &str) -> bool {
        // HTSJDK does one read, compares the entire zero-filled Java
        // byte array, and closes the stream even on a short read or error.
        let len = magic.encode_utf16().count();
        let mut short = [0; 32];
        let mut long;
        let buf = if len <= short.len() {
            &mut short[..len]
        } else {
            long = vec![0; len];
            &mut long[..]
        };
        stream.read(buf).is_ok() && buf == magic.as_bytes()
    }

    pub fn createGenotypeMap(
        &self,
        text: &str,
        alleles: &[Allele],
        chr: &str,
        pos: i32,
    ) -> Result<LazyData, Error> {
        self.position()
            .genotypes(self.legacy, text, alleles, chr, pos)
    }
}
fn decode_text(value: &str, version: Option<Version>) -> Cow<'_, str> {
    if version.is_some_and(|v| v >= Version::VCF4_3) {
        VCFPercentEncodedTextTransformer::decodePercentEncodedChars(value)
    } else {
        Cow::Borrowed(value)
    }
}
fn parse_filters<T>(
    field: &str,
    legacy: bool,
    line: i32,
    codes: impl FnOnce(&str) -> T,
    passing: impl FnOnce() -> T,
) -> Result<Option<T>, Error> {
    match field {
        C::UNFILTERED => Ok(None),
        C::PASSES_FILTERS_v3 if legacy => Ok(Some(passing())),
        C::PASSES_FILTERS_v4 if !legacy => Ok(Some(passing())),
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
        _ => Ok(Some(codes(field))),
    }
}

impl ParserState {
    // The codec state already has a lock while the record is split.
    // Reuse it to locate or reserve the INFO slot exactly once per line.
    // A reservation cannot supply rendered cells until the ordinary parser
    // and the writer have both succeeded on byte-identical INFO text.
    fn table_slot(
        &mut self, token: &str, short_table: bool, cohort_default: bool,
    ) -> Option<Arc<OnceLock<String>>> {
        if token.len() > 1024 || token == C::EMPTY_INFO_FIELD { return None; }
        let index = token.len() & 127;
        if let Some(bucket) = self.table_front.get(index) {
            for (key, slot) in bucket.iter().flatten() {
                if key.as_ref() == token { return Some(Arc::clone(slot)); }
            }
        }
        if let Some(slot) = self.table_maps.get(token) { return Some(Arc::clone(slot)); }
        if self.table_maps.len() >= 4096 || token.contains(C::END_KEY) { return None; }
        // Keep the first 128 reservations unchanged. On cohort tables with
        // diverse INFO, admit further keys only after another occurrence.
        // A miss still uses the regular parser and the normal row writer.
        if cohort_default && self.table_maps.len() >= 128 {
            if self.table_candidates.is_empty() {
                self.table_candidates.resize_with(128, String::new);
            }
            let recent = &mut self.table_candidates[index];
            if recent.as_str() != token {
                recent.clear();
                recent.push_str(token);
                return None;
            }
        }
        let slot = Arc::new(OnceLock::new());
        let key = Arc::<str>::from(token);
        if short_table {
            if self.table_front.is_empty() {
                self.table_front.resize_with(128, || [None, None]);
            }
            if let Some(entry) = self.table_front[index].iter_mut().find(|e| e.is_none()) {
                *entry = Some((Arc::clone(&key), Arc::clone(&slot)));
            }
        }
        self.table_maps.insert(key, Arc::clone(&slot));
        Some(slot)
    }

    fn cached_string(&mut self, text: &str) -> Arc<str> {
        if let Some(existing) = self.strings.get(text) {
            return Arc::clone(existing);
        }
        let stored = Arc::<str>::from(text);
        self.strings.insert(Arc::clone(&stored));
        stored
    }
    // Called only after genotype_calls has validated this same header.
    // setVCFHeader resets the cache without changing older decoded records.
    fn sample_lookup(&mut self) -> &SampleLookup {
        self.lookup.get_or_insert_with(|| {
            let header = self
                .header
                .as_deref()
                .expect("header checked by genotype_calls");
            SampleLookup {
                offsets: Arc::new(header.getSampleNameToOffset().cloned().unwrap_or_default()),
                ordered: Arc::new(
                    header
                        .getSampleNamesInOrder()
                        .unwrap_or_default()
                        .iter()
                        .cloned()
                        .map(Some)
                        .collect(),
                ),
            }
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
        Ok(LazyData::new(
            calls,
            header.getSampleNamesInOrder().unwrap_or_default().to_vec(),
            header.getSampleNameToOffset().cloned().unwrap_or_default(),
        ))
    }
    fn genotype_calls(
        &mut self,
        legacy: bool,
        raw: &str,
        alleles: &[Allele],
        chr: &str,
        pos: i32,
    ) -> Result<(&VCFHeader, Vec<Arc<Genotype>>), Error> {
        let header=self.header.as_deref().ok_or_else(||Error::new("java.lang.NullPointerException","Cannot invoke \"htsjdk.variant.vcf.VCFHeader.getColumnCount()\" because \"this.header\" is null"))?;
        let n = *self
            .genotype_slots
            .get_or_insert_with(|| (header.getColumnCount() - 8) as usize);
        let mut inline_columns = [""; 16];
        let mut extra_columns;
        let columns = if n <= inline_columns.len() {
            &mut inline_columns[..n]
        } else {
            extra_columns = vec![""; n];
            &mut extra_columns[..]
        };
        let count = ParsingUtils::splitInto(raw, columns, '\t').map_err(Error::bounds)?;
        if count != n {
            return Err(Error::malformed(self.line,format!("there are {} genotypes while the header requires that {} genotypes be present for all records at {chr}:{pos}",count as i32-1,n as i32-1)));
        }
        let mut key_slots = [""; 16];
        let mut extra_keys = Vec::new();
        let keys = split_format(
            columns
                .first()
                .ok_or_else(|| Error::bounds("Index 0 out of bounds for length 0"))?,
            &mut key_slots,
            &mut extra_keys,
        );
        let mut calls = Vec::with_capacity(n - 1);
        // Sample names belong to the current header. Calls are valid only for
        // this record's alleles, even when the next record has identical GTs.
        if self.sample_names.is_empty() {
            self.sample_names.extend(
                header
                    .getGenotypeSamples()
                    .iter()
                    .map(|s| Arc::from(s.as_str())),
            );
        }
        // One exact GT is often shared by most samples. Keep this first
        // entry outside the map without changing the per-record cache key.
        let mut first_gt: Option<(String, Arc<[Allele]>)> = None;
        let mut cache: HashMap<String, Arc<[Allele]>> = HashMap::new();
        let mut template = GenotypeBuilder::new();
        template.maxAttributes(keys.len() as i32 - 1);
        let mut value_slots = [""; 16];
        let mut extra_values = Vec::new();
        let mut integers = std::mem::take(&mut self.integer_scratch);
        // The upstream PL override is scoped to the entire record.
        let mut pl_set = false;
        for (offset, raw_sample) in columns.iter().enumerate().skip(1) {
            let sample = self.sample_names.get(offset - 1).ok_or_else(|| Error {
                class: "java.util.NoSuchElementException".into(),
                message: None,
            })?;
            // Split before percent decoding so an escaped colon remains
            // part of the value. Check the full count before field validation.
            let values = split_format(raw_sample, &mut value_slots, &mut extra_values);
            if keys.len() < values.len() {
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
            for (i, &key) in keys.iter().enumerate() {
                if key == C::GENOTYPE_KEY {
                    gt = Some(i);
                    continue;
                }
                let Some(text) = values.get(i) else {
                    continue;
                };
                let decoded = decode_text(text, self.version);
                let value = decoded.as_ref();
                if key == C::GENOTYPE_FILTER_KEY {
                    if let Some(filters) = parse_filters(
                        value,
                        legacy,
                        self.line,
                        |s| self.filters.snapshot(s, legacy),
                        Vec::new,
                    )? {
                        gb.filters(filters);
                    }
                } else if value != C::MISSING_VALUE_v4 {
                    match key {
                        C::GENOTYPE_QUALITY_KEY => {
                            if value == C::MISSING_GENOTYPE_QUALITY_v3 {
                                gb.noGQ();
                            } else {
                                // Unsigned decimal input up to 9 digits fits exactly
                                // in i32 and f64. Preserve the Java rounding path for
                                // signed, decimal-point, exponent and other tokens.
                                if value.len() <= 9
                                    && !value.is_empty()
                                    && value.as_bytes().iter().all(u8::is_ascii_digit)
                                {
                                    gb.GQ(value.parse::<i32>().expect("bounded unsigned GQ"));
                                    continue;
                                }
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
                            if let Some(v) = decode_ints(value, &mut integers) {
                                gb.ADFromSlice(v);
                            } else {
                                gb.noAD();
                            }
                        }
                        C::GENOTYPE_PL_KEY => {
                            if let Some(v) = decode_ints(value, &mut integers) {
                                gb.PLFromSlice(v);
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
                            let depth = parse_integer(value).map_err(|_| {
                                Error::new(
                                    "java.lang.NumberFormatException",
                                    format!("For input string: \"{value}\""),
                                )
                            })?;
                            gb.DP(depth);
                        }
                        _ => {
                            if self
                                .retained_format
                                .is_none_or(|wanted| wanted.contains(&key))
                            {
                                gb.attribute(key, value)?;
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
                    let decoded = decode_text(values[0], self.version);
                    let gt = decoded.as_ref();
                    let first = first_gt.as_ref().filter(|(key, _)| key == gt);
                    let call = if let Some((_, call)) = first {
                        Arc::clone(call)
                    } else if let Some(call) = cache.get(gt) {
                        Arc::clone(call)
                    } else {
                        let call =
                            Arc::<[Allele]>::from(AbstractVCFCodec::parse_call(gt, alleles)?);
                        // No following sample can reuse a newly parsed last call.
                        if offset + 1 < columns.len() {
                            if first_gt.is_none() {
                                first_gt = Some((gt.to_owned(), Arc::clone(&call)));
                            } else {
                                cache.insert(gt.to_owned(), Arc::clone(&call));
                            }
                        }
                        call
                    };
                    gb.shared_alleles(call);
                    gb.phased(gt.contains(C::PHASED));
                }
                None => {}
            }
            if self.retained_format.is_some() {
                // The reader requested only unphased alleles and selected
                // extended fields. Preserve validation of every primary field.
                gb.phased(false).noGQ().noDP().noAD().noPL().unfiltered();
            }
            calls.push(Arc::new(gb.into_genotype()));
        }
        // Never retain a large temporary allocation after an outlier.
        if integers.capacity() <= 1024 {
            integers.clear();
            self.integer_scratch = integers;
        }
        Ok((header, calls))
    }
}

// Same semantics as ParsingUtils::split, including leading and trailing
// empty strings. Larger FORMAT lists spill into the caller's reusable Vec.
fn split_format<'a, 's>(
    input: &'a str,
    slots: &'s mut [&'a str; 16],
    extras: &'s mut Vec<&'a str>,
) -> &'s [&'a str] {
    let mut fields = input.split(':');
    for i in 0..slots.len() {
        let Some(field) = fields.next() else {
            return &slots[..i];
        };
        slots[i] = field;
    }
    let Some(field) = fields.next() else {
        return slots;
    };
    extras.clear();
    extras.extend_from_slice(slots);
    extras.push(field);
    extras.extend(fields);
    extras
}

// Integer.parseInt accepts decimal digits from the BMP. Use the
// standard parser for ordinary ASCII and the shared Java-compatible
// parser on fallback. Keep each caller's distinct error behavior.
#[inline]
fn parse_integer(text: &str) -> Result<i32, String> {
    text.parse::<i32>()
        .or_else(|_| FormatUtil::new().parseInt(text))
}

fn decode_ints<'a>(value: &str, out: &'a mut Vec<i32>) -> Option<&'a [i32]> {
    out.clear();
    for part in value.split(',') {
        out.push(parse_integer(part).ok()?);
    }
    Some(out.as_slice())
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
                self.0.decode(line).map_err(|error| {
                    // Preserve the concrete error so the feature reader can
                    // add the input URI at both the first and later records.
                    use crate::htsjdk::tribble::TribbleException;
                    match error.className() {
                        "htsjdk.tribble.TribbleException" => {
                            std::io::Error::other(TribbleException::new(error.to_string()))
                        }
                        "htsjdk.tribble.TribbleException$InternalCodecException" => {
                            std::io::Error::other(TribbleException::internalCodecException(
                                error.to_string(),
                            ))
                        }
                        _ => std::io::Error::other(error),
                    }
                })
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
