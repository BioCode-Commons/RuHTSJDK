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
use super::{
    shared_contigs::{lock, Bases, Contigs, Key},
    CRAMLazyReferenceSource, CRAMReferenceSource, GaveUpException, ReferenceBases,
};
use crate::htsjdk::samtools::{
    cram::io::InputStreamUtils,
    reference::{ReferenceSequenceFile, ReferenceSequenceFileFactory, SMALL_CONTIG},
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
    rc::{self, Rc},
    sync::{Arc, Weak},
};

type FileSource<'a> = Box<dyn ReferenceSequenceFile + 'a>;
type Fetch<'a> = Box<dyn FnMut(&str) -> io::Result<Option<Vec<u8>>> + 'a>;
type SharedBases = Rc<RefCell<Box<[u8]>>>;

/// The bases of a whole contig. In HTSJDK this is one array, which any caller can change.
#[derive(Clone)]
enum Contig {
    Fixed(Bases),
    /// A caller has asked for access to the array.
    Open(SharedBases),
}

impl Contig {
    fn with<T>(&self, use_bases: impl FnOnce(&[u8]) -> T) -> Result<T, String> {
        match self {
            Self::Fixed(bases) => Ok(use_bases(bases)),
            Self::Open(bases) => {
                let bases = bases.try_borrow().map_err(|e| e.to_string())?;
                Ok(use_bases(&bases))
            }
        }
    }
    fn is(&self, other: &Bases) -> bool {
        matches!(self, Self::Fixed(bases) if Arc::ptr_eq(bases, other))
    }
}

// Equivalence: EQH-CRAM-CONTIGS
/// An entry of the cache, which does not keep its contig alive.
enum Cached {
    Fixed(Weak<Vec<u8>>, Option<Place>),
    Open(rc::Weak<RefCell<Box<[u8]>>>),
}

impl Cached {
    fn get(&self) -> Option<Contig> {
        match self {
            Self::Fixed(bases, place) => {
                let bases = bases.upgrade()?;
                if let Some((contigs, key)) = place {
                    contigs.touch(key);
                }
                Some(Contig::Fixed(bases))
            }
            Self::Open(bases) => bases.upgrade().map(Contig::Open),
        }
    }
}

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
    cache: HashMap<String, Cached>,
    backing: Option<(i32, Contig)>,
    // The contig of the last whole request. HTSJDK's region keeps the array itself, but a caller
    // of the native trait can get a copy.
    last: Option<Contig>,
    /// Like a live entry by its requested name when the writer used a name
    /// variant. The digest lookup that follows does not try variants itself.
    last_variant: Option<String>,
    /// The text, the class and the message of the last exception that a request has ended with
    failure: Option<(String, &'static str, Option<String>)>,
    /// What the sources of the same file have in common
    shared: Option<Arc<Contigs>>,
    /// For contigs that cannot be shared
    own: Arc<Contigs>,
}
impl<'a> ReferenceSource<'a> {
    pub fn fromPath(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        Ok(Self::new(Some(
            ReferenceSequenceFileFactory::getReferenceSequenceFile(path)?,
        )))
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
            last_variant: None,
            failure: None,
            shared: None,
            own: Contigs::private(),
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
            let absolute = crate::htsjdk::samtools::util::IOUtil::absolutePath(path)
                .unwrap_or_else(|_| path.to_owned());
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
    fn findInCache(&self, name: &str) -> Option<Contig> {
        self.cache.get(name)?.get()
    }
    fn addToCache(&mut self, name: &str, bases: &Bases, place: Option<Place>) {
        let entry = Cached::Fixed(Arc::downgrade(bases), place);
        self.cache.insert(name.to_owned(), entry);
    }
    // Equivalence: EQH-CRAM-REFERENCE
    /// Access the same fixed-size array held in the weak cache. Retaining
    /// the handle keeps that entry alive, including any caller mutations.
    pub fn getSharedReferenceBases(
        &mut self,
        record: &SAMSequenceRecord,
        try_variants: bool,
    ) -> io::Result<Option<SharedBases>> {
        let fixed = match self.find(record, try_variants)? {
            None => return Ok(None),
            Some(Contig::Open(bases)) => return Ok(Some(bases)),
            Some(Contig::Fixed(bases)) => bases,
        };
        // Others can use these bases. From here on this source has an array of its own.
        let bases = Rc::new(RefCell::new(fixed.to_vec().into_boxed_slice()));
        for entry in self.cache.values_mut() {
            if matches!(entry, Cached::Fixed(old, ..) if old.as_ptr() == Arc::as_ptr(&fixed)) {
                *entry = Cached::Open(Rc::downgrade(&bases));
            }
        }
        let backing = self.backing.as_mut().map(|(_, contig)| contig);
        for contig in backing.into_iter().chain(&mut self.last) {
            if contig.is(&fixed) {
                *contig = Contig::Open(Rc::clone(&bases));
            }
        }
        Ok(Some(bases))
    }
    // Equivalence: EQH-CRAM-REFERENCE
    fn find(
        &mut self,
        record: &SAMSequenceRecord,
        try_variants: bool,
    ) -> io::Result<Option<Contig>> {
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
        if let Some((bases, place)) = self.findBasesByName(name, try_variants)? {
            self.addToCache(name, &bases, place);
            return Ok(Some(Contig::Fixed(bases)));
        }
        if let Some(md5) = record.getMd5() {
            if self.fetch.is_some() {
                if let Some(mut bases) = self.findBasesByMD5(&md5.to_lowercase())? {
                    StringUtil::toUpperCaseInPlace(&mut bases);
                    let (bases, place) = self.keep_own(md5, bases);
                    self.addToCache(md5, &bases, place);
                    return Ok(Some(Contig::Fixed(bases)));
                }
            }
        }
        Ok(None)
    }
    /// A `SAMException` says that the file does not have the sequence. Any other failure ends the
    /// search, for example that of a damaged block or a wrong index.
    fn findBasesByName(&mut self, name: &str, try_variants: bool) -> io::Result<Option<Found>> {
        if !self.file.as_deref().is_some_and(|file| file.isIndexed()) {
            return Ok(None);
        }
        match self.load(name) {
            Ok(None) => (),
            Ok(found) => return Ok(found),
            Err(e) if e.is_sam_exception() => (),
            Err(e) => return Err(io::Error::other(e)),
        }
        if try_variants {
            for alias in variants(name) {
                match self.load(&alias) {
                    Ok(None) => (),
                    Ok(found) => return Ok(found),
                    Err(e) if e.is_sam_exception() => Log::getInstance("ReferenceSource")
                        .warn([format!("Sequence not found: {alias}")]),
                    Err(e) => return Err(io::Error::other(e)),
                }
            }
        }
        Ok(None)
    }
    fn keep_own(&self, name: &str, bases: Vec<u8>) -> Found {
        let bases = Arc::new(bases);
        if bases.len() < SMALL_CONTIG {
            return (bases, None);
        }
        let key = Key::Name(name.to_owned());
        let slot = self.own.slot(&key);
        self.own.put(&key, &mut lock(&slot), &bases);
        (bases, Some((Arc::clone(&self.own), key)))
    }
    // Equivalence: EQH-CRAM-CONTIGS
    /// The bases of a contig of the file in upper case. If another source of the same file has
    /// them, they are not read again.
    fn load(&mut self, name: &str) -> Result<Option<Found>, SAMException> {
        let Some(file) = self.file.as_deref_mut() else {
            return Ok(None);
        };
        let Some(identity) = file.contig_identity(name) else {
            let bases = read(file, name)?;
            return Ok(bases.map(|bases| self.keep_own(name, bases)));
        };
        let known = self.shared.take();
        let known = known.filter(|contigs| contigs.file.as_ref() == Some(&identity.file));
        let contigs = known.unwrap_or_else(|| Contigs::of(&identity.file));
        self.shared = Some(Arc::clone(&contigs));

        let key = Key::Place(identity.place);
        let slot = contigs.slot(&key);
        // Nobody else reads this contig meanwhile. Another one can be read.
        let mut loaded = lock(&slot);
        if let Some(bases) = loaded.bases.upgrade() {
            if begins_with(file, name, identity.length(), &bases) {
                contigs.touch(&key);
                return Ok(Some((bases, Some((Arc::clone(&contigs), key)))));
            }
        }
        let Some(bases) = read(file, name)? else {
            return Ok(None);
        };
        // The file can have changed while it was read, or it has turned out to be damaged.
        if file.contig_identity(name).as_ref() != Some(&identity) {
            return Ok(Some(self.keep_own(name, bases)));
        }
        let bases = Arc::new(bases);
        contigs.put(&key, &mut loaded, &bases);
        drop(loaded);
        Ok(Some((bases, Some((contigs, key)))))
    }
    // Equivalence: EQH-CRAM-PIECES
    /// A source can join others after their whole contig has already gone.
    /// As for a shared whole read, first check the beginning with its own reader.
    fn join_pieces(&mut self, name: &str) -> Option<()> {
        let file = self.file.as_deref_mut()?;
        let identity = file.contig_identity(name)?;
        if !identity.can_slice() {
            return None;
        }
        let contigs = self
            .shared
            .as_ref()
            .filter(|c| c.file.as_ref() == Some(&identity.file))
            .cloned()
            .unwrap_or_else(|| Contigs::of(&identity.file));
        let key = Key::Place(identity.place);
        if !contigs.use_pieces(&key) {
            return None;
        }
        file.getSubsequenceAt(name, 1, identity.length().min(60_000))
            .ok()??;
        if file.contig_identity(name).as_ref() != Some(&identity) {
            return None;
        }
        self.shared = Some(contigs.clone());
        self.cache.insert(
            name.to_owned(),
            Cached::Fixed(Weak::new(), Some((contigs, key))),
        );
        Some(())
    }

    // Equivalence: EQH-CRAM-PIECES
    /// Live entries (including mutable handles and digest aliases) take precedence.
    fn pieces(&mut self, seq: &SAMSequenceRecord) -> Option<()> {
        if !Contigs::scarce() {
            return None;
        }
        let name = seq.getSequenceName()?;
        match self.cache.get(name) {
            Some(Cached::Fixed(old, Some((contigs, key @ Key::Place(_))))) => {
                if old.strong_count() != 0 || !contigs.use_pieces(key) {
                    return None;
                }
            }
            None => self.join_pieces(name)?,
            _ => return None,
        }
        if let Some(md5) = seq.getMd5() {
            if self
                .findInCache(md5)
                .or_else(|| self.findInCache(&md5.to_lowercase()))
                .or_else(|| self.findInCache(&md5.to_uppercase()))
                .is_some()
            {
                return None;
            }
        }
        Some(())
    }

    // Equivalence: EQH-CRAM-PIECES
    fn read_piece_range(
        &mut self,
        seq: &SAMSequenceRecord,
        start: i32,
        length: i32,
        writing: bool,
    ) -> Option<Vec<u8>> {
        let name = seq.getSequenceName()?;
        let Cached::Fixed(_, Some((contigs, key))) = self.cache.get(name)? else {
            return None;
        };
        let file = self.file.as_deref_mut()?;
        let requested = name;
        let alias;
        let (name, identity) = match file.contig_identity(name) {
            Some(identity) => (name, identity),
            None if writing || self.last_variant.as_deref() == Some(name) => {
                // Further variants can have warnings from an earlier miss.
                alias = variants(name).into_iter().next()?;
                (alias.as_str(), file.contig_identity(&alias)?)
            }
            None => return None,
        };
        if !identity.can_slice()
            || contigs.file.as_ref() != Some(&identity.file)
            || *key != Key::Place(identity.place)
        {
            return None;
        }
        let size = identity.length() as i32;
        if start < 0 || length < 0 || (!writing && start >= size) {
            return None;
        }
        let end = start.checked_add(length)?.min(size);
        let range = start.min(size) as usize..end as usize;
        let result = contigs.read_range(file, name, &identity, range)?;
        if writing {
            self.last_variant = (name != requested).then(|| requested.to_owned());
        }
        Some(result)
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
    // Equivalence: EQH-CRAM-REFERENCE
    fn load_contig(&mut self, seq: &SAMSequenceRecord, variants: bool) -> Result<(), String> {
        self.last = self.find(seq, variants).map_err(|e| self.keep_failure(e))?;
        self.last_variant = None;
        Ok(())
    }
    /// The text of a failure. `regionError` finds the class again.
    fn keep_failure(&mut self, error: io::Error) -> String {
        let text = error.to_string();
        let thrown = error.get_ref().and_then(|e| e.downcast_ref());
        self.failure = thrown.map(|e: &SAMException| {
            let message = e.getMessage().map(str::to_owned);
            (text.clone(), e.getClassName(), message)
        });
        text
    }
}

/// Where a contig is remembered, and what it is called there
type Place = (Arc<Contigs>, Key);
/// Nobody remembers a small contig.
type Found = (Bases, Option<Place>);

fn read(file: &mut dyn ReferenceSequenceFile, name: &str) -> Result<Option<Vec<u8>>, SAMException> {
    let sequence = file.getSequence(name)?;
    Ok(sequence.map(|sequence| {
        let mut bases = sequence.into_bases();
        StringUtil::toUpperCaseInPlace(&mut bases);
        bases
    }))
}

// Equivalence: EQH-CRAM-CONTIGS
/// Read the first bases of a contig, and compare them. So this source notices like in HTSJDK if it
/// cannot read its file. A block-compressed file gets the state that it has after a complete read.
fn begins_with(
    file: &mut dyn ReferenceSequenceFile,
    name: &str,
    length: i64,
    bases: &[u8],
) -> bool {
    match file.getSubsequenceAt(name, 1, length.min(60_000)) {
        Ok(Some(start)) => {
            bases.len() as i64 == length
                && bases[..start.getBases().len()].eq_ignore_ascii_case(start.getBases())
        }
        _ => false,
    }
}
impl CRAMReferenceSource for ReferenceSource<'_> {
    fn regionError(&self, message: String) -> io::Error {
        let kept = self.failure.as_ref();
        match kept.filter(|(text, ..)| *text == message) {
            Some((_, class, message)) => {
                let thrown = SAMException::withOptionalMessageAndCause(message.as_deref(), None);
                io::Error::new(io::ErrorKind::InvalidData, thrown.ofClass(class))
            }
            None => io::Error::new(io::ErrorKind::InvalidData, message),
        }
    }
    fn getReferenceBases(
        &mut self,
        seq: &SAMSequenceRecord,
        try_variants: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        self.load_contig(seq, try_variants)?;
        let bases = self.last.as_ref();
        bases.map(|bases| bases.with(<[u8]>::to_vec)).transpose()
    }
    // Equivalence: EQH-CRAM-REFERENCE
    fn getReferenceSnapshot(
        &mut self,
        seq: &SAMSequenceRecord,
    ) -> Result<Option<Arc<Vec<u8>>>, String> {
        self.load_contig(seq, true)?;
        Ok(match &self.last {
            None => None,
            Some(Contig::Fixed(bases)) => Some(Arc::clone(bases)),
            Some(open) => Some(Arc::new(open.with(<[u8]>::to_vec)?)),
        })
    }
    fn prefersPieces(&mut self, seq: &SAMSequenceRecord) -> bool {
        self.pieces(seq).is_some()
    }
    // Equivalence: EQH-CRAM-PIECES
    fn recordBases(
        &mut self,
        seq: &SAMSequenceRecord,
        record: &crate::htsjdk::samtools::SAMRecord,
    ) -> Option<Vec<u8>> {
        if !self.prefersPieces(seq) {
            return None;
        }
        let start = record.getAlignmentStart().checked_sub(1)?;
        let span = record.reference_span()?;
        let bases = self.read_piece_range(seq, start, span, true)?;
        self.last = None;
        Some(bases)
    }
    fn getReferenceBasesByRegion(
        &mut self,
        seq: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<Vec<u8>>, String> {
        let bases = self.regionBases(seq, start, length)?;
        Ok(bases.map(ReferenceBases::into_vec))
    }
    // Equivalence: EQH-CRAM-PIECES, EQH-CRAM-VIEW
    fn regionBases(
        &mut self,
        seq: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<ReferenceBases>, String> {
        if start < 0 {
            return Err("start must be >= 0".into());
        }
        let index = seq.getSequenceIndex();
        let data = if let Some((_, data)) = self.backing.as_ref().filter(|(id, _)| *id == index) {
            data.clone()
        } else {
            if self.prefersPieces(seq) {
                if let Some(bases) = self.read_piece_range(seq, start, length, false) {
                    self.backing = None;
                    return Ok(Some(bases.into()));
                }
            }
            let Some(data) = self.find(seq, false).map_err(|e| self.keep_failure(e))? else {
                return Ok(None);
            };
            self.backing = Some((index, data.clone()));
            data
        };
        let range = |bytes: &[u8]| {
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
            Ok(start as usize..end as usize)
        };
        let bases = match &data {
            Contig::Fixed(contig) => ReferenceBases::lend(contig, range(contig)?),
            // Its holder can change it at any time.
            open => open.with(|bytes| range(bytes).map(|range| bytes[range].to_vec().into()))??,
        };
        Ok(Some(bases))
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

#[cfg(test)]
impl ReferenceSource<'_> {
    /// Exercise the eviction path without changing the process-wide heap.
    pub(crate) fn simulate_pressure(&self) {
        self.shared.as_ref().unwrap().simulate_pressure();
    }
}
