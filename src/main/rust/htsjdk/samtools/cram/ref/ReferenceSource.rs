/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Indexed CRAM reference lookup. Native HTTP access is opt-in, with
//! application-scoped settings equivalent to Java's samjdk properties.
//! Construction never contacts the checksum service. Indexed local
//! references and live cache entries take precedence over downloads.
#![allow(non_snake_case)]
use super::{CRAMLazyReferenceSource, CRAMReferenceSource, GaveUpException};
use crate::htsjdk::samtools::{
    cram::io::InputStreamUtils,
    reference::{FastaSequenceIndex, ReferenceSequenceFile, ReferenceSequenceFileFactory},
    util::{
        HttpError, HttpMethod, HttpRequest, HttpTransport, Log, NativeHttpTransport, SequenceUtil,
        StringUtil,
    },
    DefaultSettings, Defaults, SAMException, SAMSequenceRecord,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    path::Path,
    rc::{Rc, Weak},
};

type FileSource<'a> = Box<dyn ReferenceSequenceFile + 'a>;
type Fetch<'a> = Box<dyn FnMut(&str) -> io::Result<Option<Vec<u8>>> + 'a>;
type SharedBases = Rc<RefCell<Box<[u8]>>>;

// Java's URL.openStream wraps an opening IOException in RuntimeException.
// Retain its class and message as well as the underlying transport error.
#[derive(Debug)]
struct DownloadError(HttpError);

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.className())?;
        if let Some(message) = self.0.getMessageOrNull() {
            write!(f, ": {message}")?;
        }
        Ok(())
    }
}

impl std::error::Error for DownloadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

fn download(transport: &dyn HttpTransport, url: &str) -> io::Result<Option<Vec<u8>>> {
    let body = transport
        .executeForInputStream(HttpRequest::new(HttpMethod::Get, url))
        .map_err(|error| io::Error::other(DownloadError(error)))?;
    let mut input = InputStreamUtils::fromReader(body);
    InputStreamUtils::readFully(&mut input)
        .map(Some)
        .map_err(|error| {
            io::Error::other(SAMException::withMessageAndCause(
                "Exception copying stream",
                error,
            ))
        })
}

pub struct ReferenceSource<'a> {
    file: Option<FileSource<'a>>,
    fetch: Option<Fetch<'a>>,
    mask: String,
    tries: i32,
    cache: HashMap<String, Weak<RefCell<Box<[u8]>>>>,
    backing: Option<(i32, SharedBases)>,
    // The native trait returns an owned Vec. Hold one whole-sequence result
    // so the weak lookup remains useful after that copy has been returned.
    last: Option<SharedBases>,
    // Only the local read-only file reader may opt into bounded region IO.
    region_index: Option<(FastaSequenceIndex, u64)>,
}
impl<'a> ReferenceSource<'a> {
    pub fn fromPath(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        Ok(Self::new(Some(
            ReferenceSequenceFileFactory::getReferenceSequenceFile(path)?,
        )))
    }
    pub(crate) fn local_regions(path: &Path) -> Result<Self, SAMException> {
        let mut source = Self::fromPath(path)?;
        if matches!(path.extension().and_then(|s| s.to_str()), Some("fa" | "fasta" | "fna"))
            && source.file.as_ref().is_some_and(|f| f.isIndexed())
        {
            let index = ReferenceSequenceFileFactory::getFastaIndexFileName(path);
            if let (Ok(data), Ok(entries)) = (path.metadata(), FastaSequenceIndex::open(index)) {
                if data.is_file() { source.region_index = Some((entries, data.len())); }
            }
        }
        Ok(source)
    }

    fn local_region(
        &mut self, seq: &SAMSequenceRecord, start: i32, length: i32,
    ) -> Option<Vec<u8>> {
        let (index, file_size) = self.region_index.as_ref()?;
        if length <= 0 || self.fetch.is_some() || !self.cache.is_empty() {
            return None;
        }
        let name = seq.getSequenceName()?;
        let entry = index.getIndexEntry(name).ok()?;
        let size = seq.getSequenceLength();
        if start < 0 || start >= size || entry.getSize() != i64::from(size) { return None; }
        let bases = i64::from(entry.getBasesPerLine());
        let width = i64::from(entry.getBytesPerLine());
        if bases <= 0 || width != bases + 1 || entry.getLocation() < 0 { return None; }
        // Only use the direct path for a physically complete LF-wrapped
        // sequence. Uncertain layouts retain the original whole-file reader.
        let last = i64::from(size - 1);
        let offset = entry.getLocation().checked_add((last / bases).checked_mul(width)?)?
            .checked_add(last % bases)?;
        if offset as u64 >= *file_size { return None; }
        let end = start.checked_add(length)?.min(size);
        let segment = self.file.as_deref_mut()?
            .getSubsequenceAt(name, i64::from(start) + 1, i64::from(end)).ok()??;
        let mut bytes = segment.getBases().to_vec();
        if bytes.len() != (end - start) as usize { return None; }
        StringUtil::toUpperCaseInPlace(&mut bytes);
        Some(bytes)
    }

    pub fn fromFile(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        Self::fromPath(path)
    }
    pub fn fromOptionalPath(path: Option<&Path>) -> Result<Self, SAMException> {
        match path {
            Some(path) => Self::fromPath(path),
            None => Ok(Self::new(None)),
        }
    }
    pub fn new(file: Option<FileSource<'a>>) -> Self {
        Self {
            file,
            fetch: None,
            mask: Defaults::EBI_REFERENCE_SERVICE_URL_MASK.to_owned(),
            tries: 2,
            cache: HashMap::new(),
            backing: None,
            last: None,
            region_index: None,
        }
    }
    pub fn fromReferenceSequenceFile(file: impl ReferenceSequenceFile + 'a) -> Self {
        Self::new(Some(Box::new(file)))
    }
    pub fn fromPathWithFactory(
        path: Option<&Path>,
        open: impl FnOnce(&Path) -> Result<FileSource<'a>, SAMException>,
    ) -> Result<Self, SAMException> {
        Ok(Self::new(path.map(open).transpose()?))
    }
    /// Supply the URL transport explicitly. A missing stream and a failed
    /// transport are distinct. Only a checksum mismatch causes a retry.
    pub fn withOpener(
        file: Option<FileSource<'a>>,
        fetch: impl FnMut(&str) -> io::Result<Option<Vec<u8>>> + 'a,
    ) -> Self {
        let mut source = Self::new(file);
        source.fetch = Some(Box::new(fetch));
        source
    }
    /// Enable checksum lookup on a miss with an explicitly selected HTTP
    /// transport. This uses the same two checksum attempts as the local source.
    pub fn withHttpTransport(
        file: Option<FileSource<'a>>,
        transport: &'a dyn HttpTransport,
    ) -> Self {
        Self::withOpener(file, move |url| download(transport, url))
    }
    /// Enable the native HTTP transport for checksum lookup after a local miss.
    pub fn withNativeDownload(file: Option<FileSource<'a>>) -> Self {
        Self::withHttpTransport(file, &NativeHttpTransport)
    }
    /// The built-in default has no reference FASTA and downloads disabled.
    pub fn getDefaultCRAMReferenceSource() -> Box<dyn CRAMReferenceSource> {
        Box::new(CRAMLazyReferenceSource::new())
    }
    /// Resolve a local FASTA first. A checksum download is attempted only
    /// when explicitly enabled, and only after a lookup misses both caches
    /// and the indexed local source.
    pub fn getDefaultCRAMReferenceSourceWithTransport(
        settings: &DefaultSettings,
        transport: &'a dyn HttpTransport,
    ) -> Result<Box<dyn CRAMReferenceSource + 'a>, String> {
        Self::getDefaultCRAMReferenceSourceWithSettings(
            settings,
            |path| {
                let file: FileSource<'a> =
                    ReferenceSequenceFileFactory::getReferenceSequenceFile(path)?;
                Ok(file)
            },
            move |url| download(transport, url),
        )
    }
    /// Apply the supplied settings using the native FASTA and HTTP providers.
    pub fn getDefaultCRAMReferenceSourceWithNativeSettings(
        settings: &DefaultSettings,
    ) -> Result<Box<dyn CRAMReferenceSource + 'a>, String> {
        Self::getDefaultCRAMReferenceSourceWithTransport(settings, &NativeHttpTransport)
    }
    /// Parse a snapshot of Java system properties, including the samjdk.
    /// prefix. HTSJDK does not read similarly named environment variables.
    pub fn getDefaultCRAMReferenceSourceFromProperties<K: AsRef<str>, V: AsRef<str>>(
        properties: impl IntoIterator<Item = (K, V)>,
    ) -> Result<Box<dyn CRAMReferenceSource + 'a>, String> {
        let settings = Defaults::fromProperties(properties)?;
        Self::getDefaultCRAMReferenceSourceWithNativeSettings(&settings)
    }
    /// Resolve the same file, transport and lazy-source precedence using
    /// application-scoped settings and explicitly supplied openers.
    pub fn getDefaultCRAMReferenceSourceWithSettings(
        settings: &DefaultSettings,
        open: impl FnOnce(&Path) -> Result<FileSource<'a>, SAMException>,
        fetch: impl FnMut(&str) -> io::Result<Option<Vec<u8>>> + 'a,
    ) -> Result<Box<dyn CRAMReferenceSource + 'a>, String> {
        let logger = Log::getInstance("ReferenceSource");
        let file = if let Some(path) = settings.REFERENCE_FASTA.as_deref() {
            if !path.exists() {
                return Err(format!(
                    "The file specified by the reference_fasta property does not exist: {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
            let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
            logger.info([format!(
                "Default reference file {} exists, so going to use that.",
                absolute.display()
            )]);
            Some(open(path).map_err(|e| e.to_string())?)
        } else if settings.USE_CRAM_REF_DOWNLOAD {
            logger.info([
                "USE_CRAM_REF_DOWNLOAD=true, so attempting to download reference file as needed.",
            ]);
            None
        } else {
            return Ok(Box::new(CRAMLazyReferenceSource::new()));
        };
        let mut source = Self::new(file);
        if settings.USE_CRAM_REF_DOWNLOAD {
            source.fetch = Some(Box::new(fetch));
            source.mask = settings.EBI_REFERENCE_SERVICE_URL_MASK.clone();
        }
        Ok(Box::new(source))
    }
    fn findInCache(&self, name: &str) -> Option<SharedBases> {
        self.cache.get(name)?.upgrade()
    }
    fn addToCache(&mut self, name: &str, mut bytes: Vec<u8>) -> SharedBases {
        StringUtil::toUpperCaseInPlace(&mut bytes);
        let data = Rc::new(RefCell::new(bytes.into_boxed_slice()));
        self.cache.insert(name.to_owned(), Rc::downgrade(&data));
        data
    }
    /// Access the same fixed-size array held in the weak cache. Retaining
    /// the handle keeps that entry alive, including any caller mutations.
    pub fn getSharedReferenceBases(
        &mut self,
        record: &SAMSequenceRecord,
        try_variants: bool,
    ) -> io::Result<Option<SharedBases>> {
        let Some(name) = record.getSequenceName() else {
            return Ok(None);
        };
        if let Some(hit) = self.findInCache(name) {
            return Ok(Some(hit));
        }
        if let Some(md5) = record.getMd5() {
            if let Some(hit) = self
                .findInCache(md5)
                .or_else(|| self.findInCache(&md5.to_lowercase()))
                .or_else(|| self.findInCache(&md5.to_uppercase()))
            {
                return Ok(Some(hit));
            }
        }
        if let Some(bytes) = self.findBasesByName(name, try_variants) {
            return Ok(Some(self.addToCache(name, bytes)));
        }
        if let Some(md5) = record.getMd5() {
            if self.fetch.is_some() {
                if let Some(bytes) = self.findBasesByMD5(&md5.to_lowercase())? {
                    return Ok(Some(self.addToCache(md5, bytes)));
                }
            }
        }
        Ok(None)
    }
    fn findBasesByName(&mut self, name: &str, try_variants: bool) -> Option<Vec<u8>> {
        let file = self.file.as_deref_mut()?;
        if !file.isIndexed() {
            return None;
        }
        if let Ok(Some(seq)) = file.getSequence(name) {
            return Some(seq.getBases().to_vec());
        }
        if try_variants {
            for alias in variants(name) {
                match file.getSequence(&alias) {
                    Ok(Some(seq)) => return Some(seq.getBases().to_vec()),
                    Ok(None) => (),
                    Err(_) => Log::getInstance("ReferenceSource")
                        .warn([format!("Sequence not found: {alias}")]),
                }
            }
        }
        None
    }
    fn findBasesByMD5(&mut self, md5: &str) -> io::Result<Option<Vec<u8>>> {
        let Some(fetch) = self.fetch.as_mut() else {
            return Ok(None);
        };
        let url = self.mask.replacen("%s", md5, 1);
        let log = Log::getInstance("ReferenceSource");
        for _ in 0..self.tries {
            let Some(data) = fetch(&url)? else {
                return Ok(None);
            };
            log.info([format!("Downloading reference sequence: {url}")]);
            log.info([format!("Downloaded {} bytes for md5 {md5}", data.len())]);
            let computed = SequenceUtil::calculateMD5String(&data);
            if md5 == computed {
                return Ok(Some(data));
            }
            log.error([format!(
                "Downloaded sequence is corrupt: requested md5={md5}, received md5={computed}"
            )]);
        }
        Err(io::Error::other(GaveUpException::new(format!(
            "Giving up on downloading sequence for md5 {md5}"
        ))))
    }
    pub fn getDownloadTriesBeforeFailing(&self) -> i32 {
        self.tries
    }
    pub fn setDownloadTriesBeforeFailing(&mut self, tries: i32) {
        self.tries = tries;
    }
}
impl CRAMReferenceSource for ReferenceSource<'_> {
    fn getReferenceBases(
        &mut self,
        seq: &SAMSequenceRecord,
        try_variants: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        let data = self
            .getSharedReferenceBases(seq, try_variants)
            .map_err(|e| e.to_string())?;
        self.last = data;
        self.last
            .as_ref()
            .map(|bases| {
                bases
                    .try_borrow()
                    .map(|b| b.to_vec())
                    .map_err(|e| e.to_string())
            })
            .transpose()
    }
    fn getReferenceBasesByRegion(
        &mut self,
        seq: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<Vec<u8>>, String> {
        if start < 0 {
            return Err("start must be >= 0".into());
        }
        // A full sequence request or fallback establishes ordinary shared
        // cache semantics. Do not bypass or retain stale entries thereafter.
        if let Some(region) = self.local_region(seq, start, length) {
            return Ok(Some(region));
        }
        let index = seq.getSequenceIndex();
        let data = if let Some((_, data)) = self.backing.as_ref().filter(|(id, _)| *id == index) {
            data.clone()
        } else {
            let Some(data) = self
                .getSharedReferenceBases(seq, false)
                .map_err(|e| e.to_string())?
            else {
                return Ok(None);
            };
            self.backing = Some((index, data.clone()));
            data
        };
        let bytes = data.try_borrow().map_err(|e| e.to_string())?;
        if start as usize >= bytes.len() {
            return Err(format!(
                "Requested start {start} is beyond the sequence length {}",
                seq.getSequenceName().unwrap_or("null")
            ));
        }
        let end = start.wrapping_add(length).min(bytes.len() as i32);
        if end < start {
            return Err(format!("{start} > {end}"));
        }
        Ok(Some(bytes[start as usize..end as usize].to_vec()))
    }
}

fn variants(name: &str) -> Vec<String> {
    let mut values = Vec::with_capacity(2);
    match name {
        "M" => values.push("MT".to_owned()),
        "MT" => values.push("M".to_owned()),
        _ => (),
    }
    let chr = name
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("chr"))
        && !name.contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']);
    values.push(if chr {
        name[3..].to_owned()
    } else {
        format!("chr{name}")
    });
    if name == "chrM" {
        values.push("MT".to_owned());
    }
    values
}
