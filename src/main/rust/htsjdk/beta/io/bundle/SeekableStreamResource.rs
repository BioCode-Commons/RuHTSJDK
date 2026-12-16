//! Input and seekable handles refer to the same underlying cursor. A
//! signature probe seeks to zero, performs one read, then seeks to zero again.
#![allow(non_snake_case)]
use super::{
    bundle_resource::{prefix, resource_traits, Result, StreamInfo},
    BundleResource, BundleResourceBase, BundleResourceError, SignatureStream,
};
use crate::htsjdk::samtools::seekablestream::SeekableStream;
use std::{
    io::{self, Read},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone)]
struct Shared {
    inner: Arc<Mutex<Box<dyn SeekableStream + Send>>>,
    source: Option<String>,
    mark: Option<i64>,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, Box<dyn SeekableStream + Send>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}
impl Read for Shared {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if b.is_empty() {
            return Ok(0);
        }
        let n = b.len().min(i32::MAX as usize) as i32;
        Ok(self.lock().readRange(b, 0, n)?.max(0) as usize)
    }
}
impl SeekableStream for Shared {
    fn getSource(&self) -> Option<&str> {
        self.source.as_deref()
    }
    fn length(&self) -> io::Result<i64> {
        self.lock().length()
    }
    fn position(&self) -> io::Result<i64> {
        self.lock().position()
    }
    fn seek(&mut self, pos: i64) -> io::Result<()> {
        self.lock().seek(pos)
    }
    fn close(&mut self) -> io::Result<()> {
        self.lock().close()
    }
    fn eof(&self) -> io::Result<bool> {
        self.lock().eof()
    }
    fn mark_slot(&mut self) -> &mut Option<i64> {
        &mut self.mark
    }
    fn mark(&mut self, limit: i32) -> io::Result<()> {
        self.lock().mark(limit)
    }
    fn reset(&mut self) -> io::Result<()> {
        self.lock().reset()
    }
    fn markSupported(&self) -> bool {
        self.lock().markSupported()
    }
    fn readNullable(&mut self, b: Option<&mut [u8]>, offset: i32, len: i32) -> io::Result<i32> {
        self.lock().readNullable(b, offset, len)
    }
    fn read(&mut self) -> io::Result<i32> {
        self.lock().read()
    }
    fn readBuffer(&mut self, b: &mut [u8]) -> io::Result<i32> {
        self.lock().readBuffer(b)
    }
    fn readRange(&mut self, b: &mut [u8], offset: i32, len: i32) -> io::Result<i32> {
        self.lock().readRange(b, offset, len)
    }
    fn readFully(&mut self, b: &mut [u8]) -> io::Result<()> {
        self.lock().readFully(b)
    }
    fn skip(&mut self, n: i64) -> io::Result<i64> {
        self.lock().skip(n)
    }
    fn available(&self) -> io::Result<i32> {
        self.lock().available()
    }
}

#[derive(Clone)]
pub struct SeekableStreamResource {
    base: BundleResourceBase,
    info: StreamInfo,
    shared: Shared,
}
impl SeekableStreamResource {
    pub fn new<T: SeekableStream + Send + 'static>(
        source: T,
        name: &str,
        content_type: &str,
        format: Option<&str>,
    ) -> Result<Self> {
        Self::fromNullable(Some(source), Some(name), Some(content_type), format)
    }
    pub fn fromNullable<T: SeekableStream + Send + 'static>(
        source: Option<T>,
        name: Option<&str>,
        content_type: Option<&str>,
        format: Option<&str>,
    ) -> Result<Self> {
        let base = BundleResourceBase::fromNullable(name, content_type, format)?;
        // InputStreamResource validates the same argument in its constructor.
        let source =
            source.ok_or_else(|| BundleResourceError::argument("input stream cannot be null."))?;
        let label = source.getSource().map(str::to_owned);
        let shared = Shared {
            inner: Arc::new(Mutex::new(Box::new(source))),
            source: label,
            mark: None,
        };
        Ok(Self {
            base,
            shared,
            info: StreamInfo::new::<T>(),
        })
    }
    pub fn withStreamMetadata(
        source: impl SeekableStream + Send + 'static,
        name: &str,
        content_type: &str,
        format: Option<&str>,
        description: &str,
        hash: i32,
    ) -> Result<Self> {
        let mut resource = Self::new(source, name, content_type, format)?;
        resource.info = StreamInfo::named(description, hash);
        Ok(resource)
    }
}
impl BundleResource for SeekableStreamResource {
    fn base(&self) -> &BundleResourceBase {
        &self.base
    }
    fn resourceClass(&self) -> &'static str {
        "SeekableStreamResource"
    }
    fn getInputStream(&self) -> Result<Option<Box<dyn Read + Send>>> {
        Ok(Some(Box::new(self.shared.clone())))
    }
    fn getSeekableStream(&self) -> Result<Option<Box<dyn SeekableStream + Send>>> {
        Ok(Some(Box::new(self.shared.clone())))
    }
    fn getSignatureStream(&self, len: i32) -> Result<SignatureStream> {
        let mut buf = prefix(len)?;
        let mut probe = || -> io::Result<()> {
            let mut source = self.shared.lock();
            source.seek(0)?;
            source.readBuffer(&mut buf)?;
            source.seek(0)
        };
        probe().map_err(|e|BundleResourceError::io(format!("Error creating signature probe for seekable stream resource with prefix size {len}"),e))?;
        Ok(SignatureStream::new(len, buf))
    }
    fn hasInputType(&self) -> bool {
        true
    }
    fn hasSeekableStream(&self) -> bool {
        true
    }
    fn streamIdentity(&self) -> Option<u64> {
        Some(self.info.id)
    }
    // Both InputStreamResource and its seekable subclass include this handle.
    fn hashCode(&self) -> i32 {
        self.base
            .hashCode()
            .wrapping_mul(31)
            .wrapping_add(self.info.hash)
            .wrapping_mul(31)
            .wrapping_add(self.info.hash)
    }
    fn toString(&self) -> String {
        format!(
            "{}: {}: {}",
            self.base.describe(self.resourceClass()),
            self.info.text,
            self.info.text
        )
    }
}
resource_traits!(SeekableStreamResource);
