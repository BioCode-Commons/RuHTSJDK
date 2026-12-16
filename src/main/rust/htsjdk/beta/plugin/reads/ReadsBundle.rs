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
        Self::fromResources([Self::resource(reads, Type::CT_ALIGNED_READS)?])
    }
    pub fn withIndex(
        reads: impl IOPath + Send + Sync + 'static,
        index: impl IOPath + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::fromResources([
            Self::resource(reads, Type::CT_ALIGNED_READS)?,
            Self::resource(index, Type::CT_READS_INDEX)?,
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
    fn resource(path: impl IOPath + Send + Sync + 'static, kind: &str) -> Result<Resource> {
        if kind != Type::CT_ALIGNED_READS
            && matches!(path.getExtension(), Some(Ext::BAM | Ext::CRAM | Ext::SAM))
        {
            Log::getInstance("ReadsBundle").warn([format!("Provided content type \"{kind}\" for \"{}\" doesn't match derived content type \"{}\"",path.getRawInputString(),Type::CT_ALIGNED_READS)]);
        }
        Ok(Arc::new(IOPathResource::new(path, kind, None)?))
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
