//! Format and version selection for a single family of HTS codecs.
//! Registration shares the codec object. A resolution uses a snapshot of
//! matching entries and never calls plugin code while holding a registry lock.
#![allow(non_snake_case)]

use super::super::{HtsCodec, HtsDecoderOptions, HtsEncoderOptions, HtsVersion};
use crate::htsjdk::{
    beta::io::bundle::{Bundle, BundleResource, BundleResourceError as Error, SignatureStream},
    io::IOPath,
    samtools::{java_hash_order, util::Log, JavaTraversalKey},
};
use std::{
    marker::PhantomData,
    sync::{Arc, OnceLock, RwLock},
};

type Result<T> = std::result::Result<T, Error>;

struct Format<C: ?Sized> {
    name: String,
    versions: RegistryEntries<(HtsVersion, Arc<C>)>,
}

/// C is the shared codec interface, D and E are its decoder and encoder options.
pub struct HtsCodecResolver<C: ?Sized, D, E> {
    required: String,
    codecs: RwLock<RegistryEntries<Format<C>>>,
    options: PhantomData<fn(D, E)>,
}

impl JavaTraversalKey for HtsVersion {
    fn key_hash(self) -> i32 {
        self.hashCode()
    }
    fn greater(self, other: Self) -> bool {
        self.compareTo(&other) > 0
    }
}

// Keep the exact insertion order for replaying Java HashMap traversal,
// including early resizes and tree bins. Cache only indices. Replacing a
// registered codec does not disturb its slot or invalidate the order.
struct RegistryEntries<T> {
    rows: Vec<T>,
    order: OnceLock<Vec<usize>>,
}

impl<T> RegistryEntries<T> {
    fn new(rows: Vec<T>) -> Self {
        Self {
            rows,
            order: OnceLock::new(),
        }
    }

    fn push(&mut self, item: T) {
        self.rows.push(item);
        self.order.take();
    }

    fn ordered<'a, K: JavaTraversalKey + 'a>(
        &'a self,
        key: impl Fn(&'a T) -> K,
    ) -> impl Iterator<Item = &'a T> {
        let indices: &[usize] = match self.rows.len() {
            0 => &[],
            1 => &[0],
            _ => self.order.get_or_init(|| {
                // Keys were copied at registration, so no codec callback
                // runs while the resolver holds a read lock.
                let keys: Vec<_> = self.rows.iter().map(key).collect();
                java_hash_order(&keys)
            }),
        };
        indices.iter().map(|&i| &self.rows[i])
    }
}

impl<C: ?Sized> Format<C> {
    fn codecs(&self) -> impl Iterator<Item = Arc<C>> + '_ {
        self.versions
            .ordered(|v| v.0)
            .map(|(_, codec)| codec.clone())
    }
}

fn argument(message: impl Into<String>) -> Error {
    Error::new("java.lang.IllegalArgumentException", message)
}
fn plugin(message: impl Into<String>) -> Error {
    Error::new("htsjdk.beta.exception.HtsjdkPluginException", message)
}

impl<C: HtsCodec<D, E> + ?Sized, D: HtsDecoderOptions, E: HtsEncoderOptions>
    HtsCodecResolver<C, D, E>
{
    pub const NO_SUPPORTING_CODEC_ERROR: &'static str =
        "No registered codec accepts the provided resource";
    pub const MULTIPLE_SUPPORTING_CODECS_ERROR: &'static str =
        "Multiple codecs accept the provided resource";

    pub fn new(requiredContentType: impl Into<String>) -> Self {
        Self {
            required: requiredContentType.into(),
            codecs: RwLock::new(RegistryEntries::new(Vec::new())),
            options: PhantomData,
        }
    }

    pub fn registerCodec(&self, codec: Arc<C>) -> Option<Arc<C>> {
        let format = codec.getFileFormat();
        let version = codec.getVersion();
        let mut formats = self.codecs.write().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = formats.rows.iter_mut().find(|entry| entry.name == format) {
            if let Some((_, value)) = entry.versions.rows.iter_mut().find(|(v, _)| *v == version) {
                let previous = std::mem::replace(value, codec.clone());
                drop(formats);
                Log::getInstance("HtsCodecResolver").warn([format!(
                    "A previously registered HTS codec ({}) was replaced with the ({}) codec ",
                    previous.getDisplayName(),
                    codec.getDisplayName()
                )]);
                return Some(previous);
            }
            entry.versions.push((version, codec));
        } else {
            formats.push(Format {
                name: format.into(),
                versions: RegistryEntries::new(vec![(version, codec)]),
            });
        }
        None
    }

    pub fn getCodecs(&self) -> Vec<Arc<C>> {
        let formats = self.codecs.read().unwrap_or_else(|e| e.into_inner());
        let count = formats.rows.iter().map(|e| e.versions.rows.len()).sum();
        let mut snapshot = Vec::with_capacity(count);
        for entry in formats.ordered(|e| Some(e.name.as_str())) {
            snapshot.extend(entry.codecs());
        }
        snapshot
    }

    pub fn resolveForFormat(&self, format: &str) -> Vec<Arc<C>> {
        self.codecs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .rows
            .iter()
            .find(|entry| entry.name == format)
            .map(|entry| entry.codecs().collect())
            .unwrap_or_default()
    }

    pub fn resolveFormatAndVersion(&self, format: &str, version: &HtsVersion) -> Result<Arc<C>> {
        let matching = self
            .resolveForFormat(format)
            .into_iter()
            .filter(|codec| codec.getFileFormat() == format && codec.getVersion() == *version)
            .collect();
        Self::getOneOrThrow(matching, || format!("{format}/{version}"))
    }

    fn candidates(&self, format: Option<&str>) -> Vec<Arc<C>> {
        let Some(format) = format else {
            return self.getCodecs();
        };
        let candidates = self.resolveForFormat(format);
        if candidates.is_empty() {
            Log::getInstance("HtsCodecResolver").warn([format!(
                "The specified format string ({format}) does not correspond to any registered codec for content type ({})",
                self.required
            )]);
        }
        candidates
    }

    fn getPrimaryResource<'a>(
        &self,
        bundle: &'a Bundle,
        input: bool,
    ) -> Result<&'a dyn BundleResource> {
        let resource = bundle.getPrimaryResource().as_ref();
        let kind = bundle.getPrimaryContentType();
        if self.required != kind {
            return Err(argument(format!(
                "The primary content type ({kind}) for the resource does not match the requested content type ({}).",
                self.required
            )));
        }
        if input && !resource.hasInputType() {
            return Err(argument(format!(
                "The {kind} resource found ({resource}) cannot be used as an input resource"
            )));
        }
        if !input && !resource.hasOutputType() {
            return Err(argument(format!(
                "The {kind} resource found ({resource}) cannot be used as an output resource"
            )));
        }
        Ok(resource)
    }

    fn getMaxSignatureProbeLength(candidates: &[Arc<C>]) -> i32 {
        candidates
            .iter()
            .map(|codec| codec.getSignatureProbeLength())
            .max()
            .unwrap_or(0)
    }

    // The Java resolver checks presence and then calls Optional.get on a
    // fresh lookup. A plugin resource may change between those two calls.
    fn missingPath() -> Error {
        Error::new("java.util.NoSuchElementException", "No value present")
    }

    fn checkedPath(resource: &dyn BundleResource) -> Result<&dyn IOPath> {
        if resource.getIOPath().is_none() {
            return Err(argument("an IOPath resource is required"));
        }
        resource.getIOPath().ok_or_else(Self::missingPath)
    }

    fn getIOPathSignatureProbingStream(
        resource: &dyn BundleResource,
        length: i32,
    ) -> Result<SignatureStream> {
        let path = Self::checkedPath(resource)?;
        if !path.hasFileSystemProvider() {
            return Err(argument(format!(
                "The resource ({resource}) specifies a custom protocol ({}) which no registered codec claims, and for which no NIO file system provider is available",
                path.getScheme()
            )));
        }
        resource.getSignatureStream(length)
    }

    fn getSignatureProbeBuffer(
        resource: &dyn BundleResource,
        candidates: &[Arc<C>],
    ) -> Result<Vec<u8>> {
        let length = Self::getMaxSignatureProbeLength(candidates);
        let mut signature = if resource.getIOPath().is_some() {
            Self::getIOPathSignatureProbingStream(resource, length)?
        } else {
            resource.getSignatureStream(length)?
        };
        let declared = signature.getSignaturePrefixLength();
        let size = usize::try_from(declared).map_err(|_| {
            Error::new("java.lang.NegativeArraySizeException", declared.to_string())
        })?;
        if declared > i32::MAX - 8 {
            return Err(Error::new(
                "java.lang.OutOfMemoryError",
                "Requested array size exceeds VM limit",
            ));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(size)
            .map_err(|e| Error::new("java.lang.OutOfMemoryError", e.to_string()))?;
        bytes.resize(size, 0);
        let read = signature.readInto(&mut bytes, 0, size).map_err(|e| {
            Error::io(
                format!(
                    "error closing signature stream for {}",
                    resource.getDisplayName()
                ),
                e,
            )
        })?;
        signature.close();
        if read != length {
            return Err(plugin(format!("Failure to read {length} bytes from signature stream for {resource} (only read {read})")));
        }
        Ok(bytes)
    }

    // Compact only the prefix already visited. If no codec owns the
    // path, preserve the original list for ordinary signature probing.
    fn selectOwners(candidates: &mut Vec<Arc<C>>, path: &dyn IOPath) -> bool {
        let mut kept = 0;
        for i in 0..candidates.len() {
            if candidates[i].ownsURI(path) {
                candidates.swap(kept, i);
                kept += 1;
            }
        }
        if kept != 0 {
            candidates.truncate(kept);
        }
        kept != 0
    }

    fn getURIOwners(candidates: &mut Vec<Arc<C>>, path: &dyn IOPath) -> Result<bool> {
        if !Self::selectOwners(candidates, path) {
            return Ok(false);
        }
        for owner in candidates {
            if !owner.canDecodeURI(path)? {
                return Err(plugin(format!(
                    "The {} codec returned true for ownsURI but false for canDecodeURI for path: {}",
                    owner.className(), path.getURI()
                )));
            }
        }
        Ok(true)
    }

    fn resolveForDecodingIOPath(
        resource: &dyn BundleResource,
        mut candidates: Vec<Arc<C>>,
    ) -> Result<Vec<Arc<C>>> {
        let path = Self::checkedPath(resource)?;
        if candidates.is_empty() {
            return Ok(candidates);
        }
        if Self::getURIOwners(&mut candidates, path)? {
            return Ok(candidates);
        }
        Self::probeCandidates(resource, candidates, Some(path))
    }

    fn resolveForDecodingStream(
        resource: &dyn BundleResource,
        candidates: Vec<Arc<C>>,
    ) -> Result<Vec<Arc<C>>> {
        Self::probeCandidates(resource, candidates, None)
    }

    fn probeCandidates(
        resource: &dyn BundleResource,
        mut candidates: Vec<Arc<C>>,
        path: Option<&dyn IOPath>,
    ) -> Result<Vec<Arc<C>>> {
        // Each callback gets an independent cursor. The final candidate
        // can own the original bytes, including in the single-codec case.
        let mut bytes = Self::getSignatureProbeBuffer(resource, &candidates)?;
        let mut kept = 0;
        for i in 0..candidates.len() {
            let codec = &candidates[i];
            if let Some(path) = path {
                if !codec.canDecodeURI(path)? {
                    continue;
                }
            }
            let data = if i + 1 == candidates.len() {
                std::mem::take(&mut bytes)
            } else {
                bytes.clone()
            };
            let mut prefix = SignatureStream::new(data.len() as i32, data);
            if codec.canDecodeSignature(&mut prefix, resource.getDisplayName())? {
                candidates.swap(kept, i);
                kept += 1;
            }
        }
        candidates.truncate(kept);
        Ok(candidates)
    }

    pub fn resolveForDecoding(&self, bundle: &Bundle) -> Result<Arc<C>> {
        let resource = self.getPrimaryResource(bundle, true)?;
        let format = resource.getFileFormat();
        let candidates = self.candidates(format);
        let matched = if resource.getIOPath().is_some() {
            Self::resolveForDecodingIOPath(resource, candidates)?
        } else {
            Self::resolveForDecodingStream(resource, candidates)?
        };
        Self::getOneOrThrow(matched, || {
            format!("{}/{resource}", format.unwrap_or("(NONE)"))
        })
    }

    fn resolveForEncodingIOPath(
        path: &dyn IOPath,
        mut candidates: Vec<Arc<C>>,
    ) -> Result<Vec<Arc<C>>> {
        Self::selectOwners(&mut candidates, path);
        let mut kept = 0;
        for i in 0..candidates.len() {
            if candidates[i].canDecodeURI(path)? {
                candidates.swap(kept, i);
                kept += 1;
            }
        }
        candidates.truncate(kept);
        Ok(candidates)
    }

    pub fn resolveForEncoding(&self, bundle: &Bundle) -> Result<Arc<C>> {
        self.resolveForEncodingVersion(bundle, &HtsVersion::NEWEST_VERSION)
    }

    pub fn resolveForEncodingVersion(
        &self,
        bundle: &Bundle,
        version: &HtsVersion,
    ) -> Result<Arc<C>> {
        let resource = self.getPrimaryResource(bundle, false)?;
        let format = resource.getFileFormat();
        let candidates = self.candidates(format);
        // Encoding retains the first path but branches on a second lookup.
        let path = resource.getIOPath();
        let mut matched = if resource.getIOPath().is_some() {
            Self::resolveForEncodingIOPath(path.ok_or_else(Self::missingPath)?, candidates)?
        } else {
            candidates
        };
        if let Some(chosen) = Self::chosenVersion(&matched, version) {
            matched.retain(|c| c.getVersion() == chosen);
        }
        Self::getOneOrThrow(matched, || {
            format!("{}/{resource}", format.unwrap_or("(NONE)"))
        })
    }

    fn chosenVersion(codecs: &[Arc<C>], version: &HtsVersion) -> Option<HtsVersion> {
        let first = codecs.first()?;
        Some(if *version == HtsVersion::NEWEST_VERSION {
            codecs
                .iter()
                .map(|codec| codec.getVersion())
                .fold(
                    first.getVersion(),
                    |a, b| if a.compareTo(&b) > 0 { a } else { b },
                )
        } else {
            *version
        })
    }

    pub fn filterByVersion(&self, codecs: &[Arc<C>], version: &HtsVersion) -> Vec<Arc<C>> {
        let Some(chosen) = Self::chosenVersion(codecs, version) else {
            return Vec::new();
        };
        codecs
            .iter()
            .filter(|codec| codec.getVersion() == chosen)
            .cloned()
            .collect()
    }

    pub(crate) fn getOneOrThrow(
        mut resolved: Vec<Arc<C>>,
        context: impl FnOnce() -> String,
    ) -> Result<Arc<C>> {
        match resolved.len() {
            0 => Err(Error::new(
                "htsjdk.beta.exception.HtsjdkException",
                format!("{} {}", Self::NO_SUPPORTING_CODEC_ERROR, context()),
            )),
            1 => Ok(resolved.remove(0)),
            _ => {
                let description = context();
                let names = resolved
                    .iter()
                    .map(|codec| codec.getDisplayName())
                    .collect::<Vec<_>>()
                    .join("\n");
                Err(plugin(format!("{} ({})\n{names}\nThis indicates an internal error in one or more of the codecs:",
                    Self::MULTIPLE_SUPPORTING_CODECS_ERROR, description)))
            }
        }
    }
}
