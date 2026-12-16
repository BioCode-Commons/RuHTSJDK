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

//! Indexed CRAM reference lookup with a caller-owned source. An optional
//! transport callback supplies bytes for checksum-keyed lookups. This
//! module neither reads JVM properties nor accesses a remote service by
//! itself. Use DefaultSettings and a local file factory for overrides.
#![allow(non_snake_case)]
use super::{CRAMLazyReferenceSource, CRAMReferenceSource, GaveUpException};
use crate::htsjdk::samtools::{
    reference::{ReferenceSequenceFile, ReferenceSequenceFileFactory},
    util::{Log, SequenceUtil, StringUtil},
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
    /// The built-in default has no reference FASTA and downloads disabled.
    pub fn getDefaultCRAMReferenceSource() -> Box<dyn CRAMReferenceSource> {
        Box::new(CRAMLazyReferenceSource::new())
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
