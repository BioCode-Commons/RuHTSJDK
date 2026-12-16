//! A bundle path opens a new input or output on each call. The signature
//! probe performs one read into a zero-initialized array, just like HTSJDK.
#![allow(non_snake_case)]
use super::{
    bundle_resource::{prefix, resource_traits, Result},
    BundleResource, BundleResourceBase, BundleResourceError, SignatureStream,
};
use crate::htsjdk::{
    io::{HtsPath, IOPath},
    samtools::seekablestream::{SeekablePathStream, SeekableStream},
};
use std::{
    io::{Read, Write},
    sync::Arc,
};

#[derive(Clone)]
pub struct IOPathResource {
    base: BundleResourceBase,
    path: Arc<dyn IOPath + Send + Sync>,
    key: HtsPath,
}
impl IOPathResource {
    pub fn new(
        path: impl IOPath + Send + Sync + 'static,
        content_type: &str,
        format: Option<&str>,
    ) -> Result<Self> {
        Self::fromShared(Arc::new(path), content_type, format)
    }
    pub fn fromShared(
        path: Arc<dyn IOPath + Send + Sync>,
        content_type: &str,
        format: Option<&str>,
    ) -> Result<Self> {
        Self::fromNullable(Some(path), Some(content_type), format)
    }
    pub fn fromNullable(
        path: Option<Arc<dyn IOPath + Send + Sync>>,
        content_type: Option<&str>,
        format: Option<&str>,
    ) -> Result<Self> {
        let path = path.ok_or_else(|| BundleResourceError::argument("ioPath cannot be null."))?;
        let base =
            BundleResourceBase::fromNullable(Some(path.getRawInputString()), content_type, format)?;
        let key = HtsPath::new(path.getURI())?;
        Ok(Self { base, path, key })
    }
    pub fn sharedPath(&self) -> Arc<dyn IOPath + Send + Sync> {
        self.path.clone()
    }
}
impl BundleResource for IOPathResource {
    fn base(&self) -> &BundleResourceBase {
        &self.base
    }
    fn resourceClass(&self) -> &'static str {
        "IOPathResource"
    }
    fn getIOPath(&self) -> Option<&dyn IOPath> {
        Some(self.path.as_ref())
    }
    fn getInputStream(&self) -> Result<Option<Box<dyn Read + Send>>> {
        Ok(Some(self.path.getInputStream()?))
    }
    fn getOutputStream(&self) -> Result<Option<Box<dyn Write + Send>>> {
        Ok(Some(self.path.getOutputStream()?))
    }
    fn hasInputType(&self) -> bool {
        true
    }
    fn hasOutputType(&self) -> bool {
        true
    }
    fn hasSeekableStream(&self) -> bool {
        self.path.hasFileSystemProvider()
    }
    fn getSeekableStream(&self) -> Result<Option<Box<dyn SeekableStream + Send>>> {
        if !self.hasSeekableStream() {
            return Err(BundleResourceError::argument(format!("A SeekableStream cannot be obtained for a URI ({}) for which no file system provider is installed",self.path.getURI())));
        }
        if let Some(provider) = self.path.openProviderStream() {
            return provider
                .map(Some)
                .map_err(|e| BundleResourceError::io(self.toString(), e));
        }
        if ["http", "https", "ftp"]
            .iter()
            .any(|scheme| self.path.getScheme().eq_ignore_ascii_case(scheme))
        {
            return Err(BundleResourceError::new(
                "java.lang.UnsupportedOperationException",
                "Metadata-only URL providers cannot open native seekable files",
            ));
        }
        let stream = SeekablePathStream::new(self.path.toPath()?)
            .map_err(|e| BundleResourceError::io(self.toString(), e))?;
        Ok(Some(Box::new(stream)))
    }
    fn getSignatureStream(&self, len: i32) -> Result<SignatureStream> {
        if len <= 0 {
            return Err(BundleResourceError::argument(
                "signature probe length size must be > 0",
            ));
        }
        let mut input = self.path.getInputStream()?;
        let mut bytes = prefix(len)?;
        let _n = input.read(&mut bytes).map_err(|e| {
            BundleResourceError::io(
                format!("Error getting a signature probe stream with probe length {len}"),
                e,
            )
        })?;
        Ok(SignatureStream::new(len, bytes))
    }
    fn equals(&self, other: &dyn BundleResource) -> bool {
        self.resourceClass() == other.resourceClass()
            && self.base() == other.base()
            && other.getIOPath().is_some_and(|p| {
                p.getURI() == self.path.getURI()
                    || HtsPath::new(p.getURI()).is_ok_and(|k| k == self.key)
            })
    }
    fn hashCode(&self) -> i32 {
        self.base
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(self.key.hashCode())
    }
}
resource_traits!(IOPathResource);
