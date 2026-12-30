//! Read data and its optional coordinate index. Type inference only warns
//! about mismatches. The path constructor leaves the format unspecified.
#![allow(non_snake_case)]
use crate::htsjdk::{
    beta::io::{
        bundle::{
            Bundle, BundleJSON, BundleResource, BundleResourceError as Error,
            BundleResourceType as Type, IOPathResource,
        },
        IOPathUtils,
    },
    io::{HtsPath, IOPath},
    samtools::{
        util::{FileExtensions as Ext, Log},
        SamFiles,
    },
};
use std::{fmt, ops::Deref, sync::Arc};
type Resource = Arc<dyn BundleResource>;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReadsBundle(Bundle);
impl ReadsBundle {
    pub fn new(reads: impl IOPath + Send + Sync + 'static) -> Result<Self> {
        Self::fromResources([Self::toInputResource(Type::CT_ALIGNED_READS, reads)?])
    }
    pub fn withIndex(
        reads: impl IOPath + Send + Sync + 'static,
        index: impl IOPath + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::fromResources([
            Self::toInputResource(Type::CT_ALIGNED_READS, reads)?,
            Self::toInputResource(Type::CT_READS_INDEX, index)?,
        ])
    }
    pub fn fromResources(resources: impl IntoIterator<Item = Resource>) -> Result<Self> {
        Bundle::new(Type::CT_ALIGNED_READS, resources).map(Self)
    }
    pub fn getReads(&self) -> &Resource {
        self.0.getPrimaryResource()
    }
    pub fn getIndex(&self) -> Option<&Resource> {
        self.0.get(Type::CT_READS_INDEX)
    }
    pub fn getReadsBundleFromPath(path: &dyn IOPath) -> Result<Self> {
        Self::getReadsBundleFromString(&IOPathUtils::getStringFromPath(path)?)
    }
    pub fn getReadsBundleFromString(raw: &str) -> Result<Self> {
        Self::getReadsBundleFromStringWith(raw, |uri| Ok(HtsPath::new(uri)?))
    }
    pub fn getReadsBundleFromStringWith<T: IOPath + Send + Sync + 'static>(
        raw: &str,
        make: impl Fn(&str) -> Result<T>,
    ) -> Result<Self> {
        Self::fromResources(
            BundleJSON::toBundleWith(raw, make)?
                .getResources()
                .iter()
                .cloned(),
        )
    }
    pub fn resolveIndex(reads: impl IOPath + Send + Sync + 'static) -> Result<Self> {
        Self::resolveIndexWith(reads, |raw| Ok(HtsPath::new(raw)?))
    }
    pub fn resolveIndexWith<T: IOPath + Send + Sync + 'static>(
        reads: impl IOPath + Send + Sync + 'static,
        make: impl FnOnce(&str) -> Result<T>,
    ) -> Result<Self> {
        if reads.hasFileSystemProvider() {
            if let Some(index) = SamFiles::findIndex(reads.toPath()?) {
                let uri = HtsPath::new(&index.to_string_lossy())?;
                return Self::withIndex(reads, make(uri.getURIString())?);
            }
        }
        Self::new(reads)
    }
    fn toInputResource(kind: &str, path: impl IOPath + Send + Sync + 'static) -> Result<Resource> {
        // Inference runs for the primary path too. It is advisory only.
        if let Some((inferred, _)) = Self::getInferredContentTypes(&path) {
            if kind != inferred {
                Log::getInstance("ReadsBundle").warn([format!(
                    "Provided content type \"{kind}\" for \"{}\" doesn't match derived content type \"{inferred}\"",
                    path.getRawInputString()
                )]);
            }
        }
        Ok(Arc::new(IOPathResource::new(path, kind, None)?))
    }
    fn getInferredContentTypes(path: &dyn IOPath) -> Option<(&'static str, &'static str)> {
        let format = match path.getExtension()? {
            Ext::BAM => Type::FMT_READS_BAM,
            Ext::CRAM => Type::FMT_READS_CRAM,
            Ext::SAM => Type::FMT_READS_SAM,
            _ => return None,
        };
        Some((Type::CT_ALIGNED_READS, format))
    }
    pub fn intoBundle(self) -> Bundle {
        self.0
    }
}
impl AsRef<Bundle> for ReadsBundle {
    fn as_ref(&self) -> &Bundle {
        &self.0
    }
}
impl Deref for ReadsBundle {
    type Target = Bundle;
    fn deref(&self) -> &Bundle {
        &self.0
    }
}
impl fmt::Display for ReadsBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}
