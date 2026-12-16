//! A caller-owned output represented by shared, serialized write handles.
#![allow(non_snake_case)]
use super::{
    bundle_resource::{resource_traits, Result, StreamInfo},
    BundleResource, BundleResourceBase, BundleResourceError, SignatureStream,
};
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
struct Output(Arc<Mutex<Box<dyn Write + Send>>>);
impl Write for Output {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).flush()
    }
}
#[derive(Clone)]
pub struct OutputStreamResource {
    base: BundleResourceBase,
    output: Output,
    info: StreamInfo,
}
impl OutputStreamResource {
    pub fn new<T: Write + Send + 'static>(
        output: T,
        name: &str,
        content_type: &str,
        format: Option<&str>,
    ) -> Result<Self> {
        Self::fromNullable(Some(output), Some(name), Some(content_type), format)
    }
    pub fn fromNullable<T: Write + Send + 'static>(
        output: Option<T>,
        name: Option<&str>,
        content_type: Option<&str>,
        format: Option<&str>,
    ) -> Result<Self> {
        let base = BundleResourceBase::fromNullable(name, content_type, format)?;
        let output =
            output.ok_or_else(|| BundleResourceError::argument("output stream cannot be null."))?;
        Ok(Self {
            base,
            output: Output(Arc::new(Mutex::new(Box::new(output)))),
            info: StreamInfo::new::<T>(),
        })
    }
    pub fn withStreamMetadata(
        output: impl Write + Send + 'static,
        name: &str,
        content_type: &str,
        format: Option<&str>,
        description: &str,
        hash: i32,
    ) -> Result<Self> {
        let mut resource = Self::new(output, name, content_type, format)?;
        resource.info = StreamInfo::named(description, hash);
        Ok(resource)
    }
}
impl BundleResource for OutputStreamResource {
    fn base(&self) -> &BundleResourceBase {
        &self.base
    }
    fn resourceClass(&self) -> &'static str {
        "OutputStreamResource"
    }
    fn getOutputStream(&self) -> Result<Option<Box<dyn Write + Send>>> {
        Ok(Some(Box::new(self.output.clone())))
    }
    fn getSignatureStream(&self, _len: i32) -> Result<SignatureStream> {
        Err(BundleResourceError::new("htsjdk.beta.exception.HtsjdkException","Cannot create a signature stream for an output stream resource. Use hasInputType to determine if signature stream "))
    }
    fn hasOutputType(&self) -> bool {
        true
    }
    fn streamIdentity(&self) -> Option<u64> {
        Some(self.info.id)
    }
    fn hashCode(&self) -> i32 {
        self.base
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(self.info.hash)
    }
    fn toString(&self) -> String {
        format!(
            "{}: {}",
            self.base.describe(self.resourceClass()),
            self.info.text
        )
    }
}
resource_traits!(OutputStreamResource);
