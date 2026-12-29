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

//! VCF header reconciliation, dictionary replacement, numeric parsing,
//! and temporary indexed VCF output. Temporary files and their sidecars
//! are removed when the owning guard is dropped.
#![allow(non_snake_case)]
use super::{
    VCFCodecError, VCFCompoundHeaderLine, VCFContigHeaderLine, VCFEncoderError, VCFFileReader,
    VCFHeader, VCFHeaderLine, VCFHeaderLineError, VCFHeaderLineType as Type,
    VCFHeaderVersion as Version, VCFMetadataLine as Line, VCFReader,
};
use crate::htsjdk::{
    samtools::{
        util::{FileExtensions, FormatUtil, IOUtil},
        SAMSequenceDictionary,
    },
    tribble::TribbleException,
    variant::{
        utils::GeneralUtils,
        variantcontext::{
            writer::{Options, VariantContextWriterBuilder},
            VariantContextError,
        },
    },
};
use std::{
    collections::{HashMap, HashSet},
    fmt, fs,
    hash::{BuildHasher, RandomState},
    io,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub enum VCFUtilsError {
    Header(VCFHeaderLineError),
    IllegalState(String),
    IllegalArgument(String),
    NullPointer(String),
    NumberFormat(String),
    Io(io::Error),
}
use VCFUtilsError as Error;
impl Error {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Header(e) => e.className(),
            Self::IllegalState(_) => "java.lang.IllegalStateException",
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::NumberFormat(_) => "java.lang.NumberFormatException",
            Self::Io(e) => Self::io_class(e),
        }
    }
    // Reader and writer traits carry their native error payloads through
    // io::Error. Retain the upstream distinction between format, argument
    // and physical I/O failures without discarding the original cause.
    fn io_class(e: &io::Error) -> &'static str {
        let Some(source) = e.get_ref() else {
            return "java.io.IOException";
        };
        if let Some(error) = source.downcast_ref::<TribbleException>() {
            return error.getClassName();
        }
        if let Some(error) = source.downcast_ref::<VCFHeaderLineError>() {
            return error.className();
        }
        if source.is::<crate::htsjdk::samtools::util::RuntimeIOException>() {
            return "htsjdk.samtools.util.RuntimeIOException";
        }
        let class = source
            .downcast_ref::<VariantContextError>()
            .map(VariantContextError::className)
            .or_else(|| {
                source
                    .downcast_ref::<VCFEncoderError>()
                    .map(VCFEncoderError::className)
            })
            .or_else(|| {
                source
                    .downcast_ref::<VCFCodecError>()
                    .map(VCFCodecError::className)
            });
        match class {
            Some("java.lang.IllegalArgumentException") => "java.lang.IllegalArgumentException",
            Some("java.lang.IllegalStateException") => "java.lang.IllegalStateException",
            Some("java.lang.NumberFormatException") => "java.lang.NumberFormatException",
            Some("java.lang.NullPointerException") => "java.lang.NullPointerException",
            Some("htsjdk.tribble.TribbleException") => "htsjdk.tribble.TribbleException",
            Some("htsjdk.tribble.TribbleException$InvalidHeader") => {
                "htsjdk.tribble.TribbleException$InvalidHeader"
            }
            Some("htsjdk.tribble.TribbleException$MalformedFeatureFile") => {
                "htsjdk.tribble.TribbleException$MalformedFeatureFile"
            }
            _ => "java.io.IOException",
        }
    }

    pub fn getMessage(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header(e) => fmt::Display::fmt(e, f),
            Self::Io(e) => fmt::Display::fmt(e, f),
            Self::IllegalState(s)
            | Self::IllegalArgument(s)
            | Self::NullPointer(s)
            | Self::NumberFormat(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Header(e) => Some(e),
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}
impl From<VCFHeaderLineError> for Error {
    fn from(e: VCFHeaderLineError) -> Self {
        Self::Header(e)
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Owns a temporary data file and the path of its optional sidecar. Cleanup
/// is registered before indexing, so even partially written output is removed
/// on failure. Keep this guard alive while accessing either file.
#[derive(Debug)]
pub struct TemporaryIndexedVcf {
    path: PathBuf,
    index: Option<PathBuf>,
}
impl TemporaryIndexedVcf {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn indexPath(&self) -> Option<&Path> {
        self.index.as_deref()
    }
}
impl AsRef<Path> for TemporaryIndexedVcf {
    fn as_ref(&self) -> &Path {
        self.path()
    }
}
impl Drop for TemporaryIndexedVcf {
    fn drop(&mut self) {
        if let Some(path) = &self.index {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_file(&self.path);
    }
}

struct ConflictWarnings {
    enabled: bool,
    issued: HashSet<String>,
}
impl ConflictWarnings {
    fn warn(&mut self, line: &Line, message: impl FnOnce() -> String) {
        if self.enabled && self.issued.insert(line.getKey().to_owned()) {
            eprintln!("{}", message());
        }
    }
}
fn compound(line: &Line) -> Option<&VCFCompoundHeaderLine> {
    match line {
        Line::Info(x) => Some(x),
        Line::Format(x) => Some(x),
        _ => None,
    }
}
fn check_version(versions: &mut Vec<Version>, next: Option<Version>) -> Result<(), Error> {
    let Some(v) = next else { return Ok(()) };
    if !versions.contains(&v) {
        versions.push(v);
    }
    if versions.len() > 1 && versions.contains(&Version::VCF4_3) {
        // A JVM HashSet can enumerate several incompatible versions in
        // identity-hash order. List them in encounter order in Rust.
        let others = versions
            .iter()
            .filter(|v| **v != Version::VCF4_3)
            .map(|v| v.getVersionString())
            .collect::<Vec<_>>()
            .join(" ");
        return Err(Error::IllegalArgument(format!(
            "Attempt to merge version {} header with incompatible header version {others}",
            Version::VCF4_3.getVersionString()
        )));
    }
    Ok(())
}

fn merge_pair(
    header: &mut VCFHeader,
    original: &mut Line,
    incoming: &Line,
    warnings: &mut ConflictWarnings,
) -> Result<(), Error> {
    if original == incoming {
        return Ok(());
    }
    if std::mem::discriminant(original) != std::mem::discriminant(incoming)
        || (matches!(incoming, Line::Filter(_)) && incoming.getID() != original.getID())
    {
        return Err(Error::IllegalState(format!(
            "Incompatible header types: {incoming} {original}"
        )));
    }
    if let (Some(new), Some(old)) = (compound(incoming), compound(original)) {
        let different_description = new.getDescription() != old.getDescription();
        if !new.equalsExcludingDescription(old) {
            match (new.getType(),old.getType()){
                (a,b) if a==b=>{
                    warnings.warn(incoming,||format!(
                        "Promoting header field Number to . due to number differences in header lines: {incoming} {original}"));
                    header.promote_count(original);
                    match original{
                        Line::Info(x)=>x.setNumberToUnbounded(),
                        Line::Format(x)=>x.setNumberToUnbounded(),
                        _=>unreachable!("compound declaration"),
                    }
                }
                // HTSJDK 5.0.0 leaves the first declaration in the map
                // in both directions, even when that declaration is Integer.
                (Type::Integer,Type::Float)|(Type::Float,Type::Integer)=>{
                    warnings.warn(incoming,||format!("Promoting Integer to Float in header: {original}"));
                }
                _=>return Err(Error::IllegalState(format!(
                    "Incompatible header types, collision between these two types: {incoming} {original}"))),
            }
        }
        if different_description {
            warnings.warn(incoming,||format!("Allowing unequal description fields through: keeping {original} excluding {incoming}"));
        }
    } else if !matches!(incoming, Line::Filter(_)) {
        warnings.warn(incoming,||format!("Ignoring header line already in map: this header line = {incoming} already present header = {original}"));
    }
    Ok(())
}

// java.io.File.getName() keeps a final "." or ".." component. Path::file_name
// skips the former and returns None for the latter, which can wrongly attach
// the parent directory's assembly name to a contig.
fn reference_name(path: &Path) -> String {
    path.to_string_lossy()
        .trim_end_matches(std::path::MAIN_SEPARATOR)
        .rsplit(std::path::MAIN_SEPARATOR)
        .next()
        .unwrap_or_default()
        .to_owned()
}

pub struct VCFUtils;
impl VCFUtils {
    /// Reconcile sorted declarations in input-header order. This takes
    /// mutable headers because promoting Number to "." also changes the
    /// first declaration in its source header, including before later errors.
    pub fn smartMergeHeaders(
        headers: &mut [VCFHeader],
        emitWarnings: bool,
    ) -> Result<Vec<Line>, Error> {
        let mut warnings = ConflictWarnings {
            enabled: GeneralUtils::DEBUG_MODE_ENABLED && emitWarnings,
            issued: HashSet::new(),
        };
        let mut versions = Vec::new();
        let mut keys = HashMap::<String, usize>::new();
        let mut merged = Vec::<(usize, Line)>::new();
        for i in 0..headers.len() {
            let lines = headers[i].getMetaDataInSortedOrder()?;
            check_version(&mut versions, headers[i].getVCFHeaderVersion())?;
            for line in lines {
                let key = match line.getID() {
                    Some(id) => format!("{}-{id}", line.getKey()),
                    None => line.getKey().to_owned(),
                };
                if let Some(&index) = keys.get(&key) {
                    let (source, old) = &mut merged[index];
                    merge_pair(&mut headers[*source], old, &line, &mut warnings)?;
                } else {
                    keys.insert(key, merged.len());
                    merged.push((i, line));
                }
            }
        }
        Ok(merged.into_iter().map(|(_, line)| line).collect())
    }
    pub fn withUpdatedContigs(
        oldHeader: &VCFHeader,
        referenceFile: Option<&Path>,
        refDict: &SAMSequenceDictionary,
    ) -> Result<VCFHeader, Error> {
        let lines = Self::withUpdatedContigsAsLines(
            &oldHeader.getMetaDataInInputOrder(),
            referenceFile,
            refDict,
        )?;
        Ok(VCFHeader::fromMetaDataAndSamples(
            lines,
            oldHeader.getGenotypeSamples().to_vec(),
        )?)
    }
    pub fn withUpdatedContigsAsLines(
        oldLines: &[Line],
        referenceFile: Option<&Path>,
        refDict: &SAMSequenceDictionary,
    ) -> Result<Vec<Line>, Error> {
        Self::withUpdatedContigsAsLinesWithNameOnly(oldLines, referenceFile, refDict, false)
    }
    /// The input corresponds to the ordered set of the Java overload.
    pub fn withUpdatedContigsAsLinesWithNameOnly(
        oldLines: &[Line],
        referenceFile: Option<&Path>,
        refDict: &SAMSequenceDictionary,
        referenceNameOnly: bool,
    ) -> Result<Vec<Line>, Error> {
        let mut lines = oldLines
            .iter()
            .filter(|l| !matches!(l, Line::Contig(_)) && l.getKey() != VCFHeader::REFERENCE_KEY)
            .cloned()
            .collect::<Vec<_>>();
        lines.extend(
            Self::makeContigHeaderLines(refDict, referenceFile)?
                .into_iter()
                .map(Line::Contig),
        );
        if let Some(path) = referenceFile {
            let reference = if referenceNameOnly {
                let name = reference_name(path);
                name.rsplit_once('.')
                    .map_or(name.as_str(), |(stem, _)| stem)
                    .to_owned()
            } else {
                let full = IOUtil::file_absolute_path(&IOUtil::java_file(path));
                format!("file://{}", full.display())
            };
            lines.push(VCFHeaderLine::new(VCFHeader::REFERENCE_KEY, reference)?.into());
        }
        Ok(lines)
    }
    pub fn makeContigHeaderLines(
        refDict: &SAMSequenceDictionary,
        referenceFile: Option<&Path>,
    ) -> Result<Vec<VCFContigHeaderLine>, Error> {
        let assembly = referenceFile.and_then(|path| {
            let name = reference_name(path);
            if name.contains("v37") || name.contains("b37") {
                Some("b37")
            } else {
                ["b36", "hg18", "hg19", "hg38"]
                    .into_iter()
                    .find(|label| name.contains(label))
            }
        });
        refDict
            .getSequences()
            .iter()
            .map(|r| VCFContigHeaderLine::fromSequenceRecord(r, assembly).map_err(Error::from))
            .collect()
    }
    /// Java Double.parseDouble plus unpadded, case-insensitive spellings of
    /// signed NaN, INF and INFINITY. Java's ordinary whitespace rule still
    /// applies to exact-case NaN and Infinity.
    pub fn parseVcfDouble(s: &str) -> Result<f64, Error> {
        let token = s.trim_matches(|c: char| c <= ' ');
        let parsed = if matches!(token, "?" | "-?") {
            Err(format!("For input string: \"{token}\""))
        } else {
            FormatUtil::new().parseDouble(token)
        };
        parsed.or_else(|msg| {
            let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
            if unsigned.eq_ignore_ascii_case("nan") {
                Ok(f64::NAN)
            } else if unsigned.eq_ignore_ascii_case("inf")
                || unsigned.eq_ignore_ascii_case("infinity")
            {
                Ok(if s.starts_with('-') {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                })
            } else {
                Err(Error::NumberFormat(msg))
            }
        })
    }
    pub fn createTemporaryIndexedVcfFile<'a>(
        prefix: &str,
        suffix: impl Into<Option<&'a str>>,
    ) -> Result<TemporaryIndexedVcf, Error> {
        Self::createTemporaryIndexedVcfIn(&std::env::temp_dir(), prefix, suffix)
    }
    /// Choose an explicit private temporary directory when the process-wide
    /// default is unsuitable. Only the data file is created at this point.
    pub fn createTemporaryIndexedVcfIn<'a>(
        directory: &Path,
        prefix: &str,
        suffix: impl Into<Option<&'a str>>,
    ) -> Result<TemporaryIndexedVcf, Error> {
        if prefix.encode_utf16().count() < 3 {
            return Err(Error::IllegalArgument(format!(
                "Prefix string \"{prefix}\" too short: length must be at least 3"
            )));
        }
        let suffix = suffix.into().ok_or_else(|| {
            Error::NullPointer(
                "Cannot invoke \"String.endsWith(String)\" because \"suffix\" is null".into(),
            )
        })?;
        let prefix = Path::new(prefix)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let index_ext = if suffix.ends_with(FileExtensions::COMPRESSED_VCF) {
            Some(FileExtensions::COMPRESSED_VCF_INDEX)
        } else if suffix.ends_with(FileExtensions::VCF) {
            Some(FileExtensions::VCF_INDEX)
        } else {
            None
        };
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let random = RandomState::new();
        for trial in 0..1024_u32 {
            let id = random.hash_one(trial);
            let filename = format!("{prefix}{id}{suffix}");
            if Path::new(&filename).file_name() != Some(std::ffi::OsStr::new(&filename)) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Unable to create temporary file",
                )
                .into());
            }
            let path = directory.join(&filename);
            let index = index_ext.map(|ext| directory.join(format!("{filename}{ext}")));
            if let Some(i) = &index {
                match fs::symlink_metadata(i) {
                    Ok(_) => continue,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            match options.open(&path) {
                Ok(_) => return Ok(TemporaryIndexedVcf { path, index }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Unable to create temporary file",
        )
        .into())
    }
}

impl VCFUtils {
    /// Re-encode a .vcf or .vcf.gz input and build the corresponding index
    /// during the write. The input does not need an existing index.
    pub fn createTemporaryIndexedVcfFromInput(
        input: impl AsRef<Path>,
        tempFilePrefix: &str,
    ) -> Result<TemporaryIndexedVcf, Error> {
        Self::createTemporaryIndexedVcfFromInputIn(&std::env::temp_dir(), input, tempFilePrefix)
    }

    /// The explicit-directory overload keeps the data and index together
    /// without changing the process-wide temporary directory.
    pub fn createTemporaryIndexedVcfFromInputIn(
        directory: &Path,
        input: impl AsRef<Path>,
        tempFilePrefix: &str,
    ) -> Result<TemporaryIndexedVcf, Error> {
        let input = input.as_ref();
        let absolute = if input.is_absolute() {
            input.to_owned()
        } else {
            std::env::current_dir()?.join(input)
        };
        let name = absolute.to_string_lossy();
        let extension = if name.ends_with(FileExtensions::VCF) {
            FileExtensions::VCF
        } else if name.ends_with(FileExtensions::COMPRESSED_VCF) {
            FileExtensions::COMPRESSED_VCF
        } else {
            return Err(Error::IllegalArgument(format!(
                "couldn't find a {} or {} ending for input file {name}",
                FileExtensions::VCF,
                FileExtensions::COMPRESSED_VCF,
            )));
        };

        let output = Self::createTemporaryIndexedVcfIn(directory, tempFilePrefix, extension)?;
        let mut reader = VCFFileReader::withRequirement(input, false)?;
        let result = (|| -> Result<(), Error> {
            let mut writer = VariantContextWriterBuilder::new()
                .setReferenceDictionary(reader.getFileHeader().getSequenceDictionary()?)
                .setOptions([Options::INDEX_ON_THE_FLY])
                .setOutputFile(output.path())?
                .build()?;
            let write = (|| -> io::Result<()> {
                writer.writeHeader(reader.getFileHeader())?;
                for record in reader.iterator()? {
                    writer.add(record?)?;
                }
                Ok(())
            })();
            // Preserve the first failure and still close both resources in
            // the same order as the Java try-with-resources declaration.
            write.and(writer.close())?;
            Ok(())
        })();
        let closed = reader.close();
        result?;
        closed?;
        Ok(output)
    }
}
