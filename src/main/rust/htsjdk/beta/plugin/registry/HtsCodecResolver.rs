//! Format and version selection for a single family of HTS codecs.
//! Registration shares the codec object. A resolution uses a snapshot of
//! matching entries and never calls plugin code while holding a registry lock.
#![allow(non_snake_case)]

use super::super::{HtsCodec, HtsDecoderOptions, HtsEncoderOptions, HtsVersion};
use crate::htsjdk::{
    beta::io::bundle::{Bundle, BundleResource, BundleResourceError as Error, SignatureStream},
    samtools::util::Log,
};
use std::{
    marker::PhantomData,
    sync::{Arc, RwLock},
};

type Result<T> = std::result::Result<T, Error>;

struct Format<C: ?Sized> {
    name: String,
    versions: Vec<(HtsVersion, Arc<C>)>,
}

/// C is the shared codec interface, D and E are its decoder and encoder options.
pub struct HtsCodecResolver<C: ?Sized, D, E> {
    required: String,
    codecs: RwLock<Vec<Format<C>>>,
    options: PhantomData<fn(D, E)>,
}

// Preserve HashMap traversal order for ordinary non-tree bins, including
// formats or versions with equal bucket numbers. No hash order is guaranteed
// by the Java API for custom registries with many collisions.
fn bucket(hash: i32, entries: usize) -> usize {
    let capacity = 16usize.max((entries + entries.div_ceil(3)).next_power_of_two());
    let hash = hash as u32;
    ((hash ^ (hash >> 16)) as usize) & (capacity - 1)
}
fn string_hash(text: &str) -> i32 {
    text.encode_utf16()
        .fold(0i32, |h, ch| h.wrapping_mul(31).wrapping_add(i32::from(ch)))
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
            codecs: RwLock::new(Vec::new()),
            options: PhantomData,
        }
    }

    pub fn registerCodec(&self, codec: Arc<C>) -> Option<Arc<C>> {
        let format = codec.getFileFormat();
        let version = codec.getVersion();
        let mut formats = self.codecs.write().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = formats.iter_mut().find(|entry| entry.name == format) {
            if let Some((_, value)) = entry.versions.iter_mut().find(|(v, _)| *v == version) {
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
            let count = entry.versions.len();
            entry
                .versions
                .sort_by_key(|(v, _)| bucket(v.hashCode(), count));
        } else {
            formats.push(Format {
                name: format.into(),
                versions: vec![(version, codec)],
            });
            let count = formats.len();
            formats.sort_by_key(|entry| bucket(string_hash(&entry.name), count));
        }
        None
    }

    pub fn getCodecs(&self) -> Vec<Arc<C>> {
        self.codecs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .flat_map(|entry| entry.versions.iter().map(|(_, codec)| codec.clone()))
            .collect()
    }

    pub fn resolveForFormat(&self, format: &str) -> Vec<Arc<C>> {
        self.codecs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|entry| entry.name == format)
            .map(|entry| {
                entry
                    .versions
                    .iter()
                    .map(|(_, codec)| codec.clone())
                    .collect()
            })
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

    fn candidates(&self, resource: &dyn BundleResource) -> Vec<Arc<C>> {
        let Some(format) = resource.getFileFormat() else {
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

    fn primary<'a>(&self, bundle: &'a Bundle, input: bool) -> Result<&'a dyn BundleResource> {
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

    fn signature(resource: &dyn BundleResource, candidates: &[Arc<C>]) -> Result<Vec<u8>> {
        let length = candidates
            .iter()
            .map(|codec| codec.getSignatureProbeLength())
            .max()
            .unwrap_or(0);
        if let Some(path) = resource.getIOPath() {
            if !path.hasFileSystemProvider() {
                return Err(argument(format!(
                    "The resource ({resource}) specifies a custom protocol ({}) which no registered codec claims, and for which no NIO file system provider is available",
                    path.getScheme()
                )));
            }
        }
        let mut signature = resource.getSignatureStream(length)?;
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

    fn resolve_input(
        resource: &dyn BundleResource,
        candidates: Vec<Arc<C>>,
    ) -> Result<Vec<Arc<C>>> {
        let path = resource.getIOPath();
        if let Some(path) = path {
            if candidates.is_empty() {
                return Ok(Vec::new());
            }
            let owners: Vec<_> = candidates
                .iter()
                .filter(|codec| codec.ownsURI(path))
                .cloned()
                .collect();
            if !owners.is_empty() {
                for owner in &owners {
                    if !owner.canDecodeURI(path)? {
                        return Err(plugin(format!(
                            "The {} codec returned true for ownsURI but false for canDecodeURI for path: {}",
                            owner.className(), path.getURI()
                        )));
                    }
                }
                return Ok(owners);
            }
        }
        // Probe once, then give each candidate an independent cursor.
        let bytes = Self::signature(resource, &candidates)?;
        let mut matched = Vec::new();
        for codec in candidates {
            if let Some(path) = path {
                if !codec.canDecodeURI(path)? {
                    continue;
                }
            }
            let mut prefix = SignatureStream::new(bytes.len() as i32, bytes.as_slice());
            if codec.canDecodeSignature(&mut prefix, resource.getDisplayName())? {
                matched.push(codec);
            }
        }
        Ok(matched)
    }

    pub fn resolveForDecoding(&self, bundle: &Bundle) -> Result<Arc<C>> {
        let resource = self.primary(bundle, true)?;
        let matched = Self::resolve_input(resource, self.candidates(resource))?;
        Self::getOneOrThrow(matched, || {
            format!(
                "{}/{resource}",
                resource.getFileFormat().unwrap_or("(NONE)")
            )
        })
    }

    pub fn resolveForEncoding(&self, bundle: &Bundle) -> Result<Arc<C>> {
        self.resolveForEncodingVersion(bundle, &HtsVersion::NEWEST_VERSION)
    }

    pub fn resolveForEncodingVersion(
        &self,
        bundle: &Bundle,
        version: &HtsVersion,
    ) -> Result<Arc<C>> {
        let resource = self.primary(bundle, false)?;
        let candidates = self.candidates(resource);
        let filtered = if let Some(path) = resource.getIOPath() {
            let owners: Vec<_> = candidates
                .iter()
                .filter(|codec| codec.ownsURI(path))
                .cloned()
                .collect();
            let candidates = if owners.is_empty() {
                candidates
            } else {
                owners
            };
            let mut filtered = Vec::new();
            for codec in candidates {
                if codec.canDecodeURI(path)? {
                    filtered.push(codec);
                }
            }
            filtered
        } else {
            candidates
        };
        let matched = self.filterByVersion(&filtered, version);
        Self::getOneOrThrow(matched, || {
            format!(
                "{}/{resource}",
                resource.getFileFormat().unwrap_or("(NONE)")
            )
        })
    }

    pub fn filterByVersion(&self, codecs: &[Arc<C>], version: &HtsVersion) -> Vec<Arc<C>> {
        let Some(first) = codecs.first() else {
            return Vec::new();
        };
        let chosen = if *version == HtsVersion::NEWEST_VERSION {
            codecs
                .iter()
                .map(|codec| codec.getVersion())
                .fold(
                    first.getVersion(),
                    |a, b| if a.compareTo(&b) > 0 { a } else { b },
                )
        } else {
            *version
        };
        codecs
            .iter()
            .filter(|codec| codec.getVersion() == chosen)
            .cloned()
            .collect()
    }

    pub fn getOneOrThrow(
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
                let names = resolved
                    .iter()
                    .map(|codec| codec.getDisplayName())
                    .collect::<Vec<_>>()
                    .join("\n");
                Err(plugin(format!("{} ({})\n{names}\nThis indicates an internal error in one or more of the codecs:",
                    Self::MULTIPLE_SUPPORTING_CODECS_ERROR, context())))
            }
        }
    }
}
