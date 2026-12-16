//! A sequential input supports a single signature probe. Once the probe is
//! requested, subsequent handles read through the same buffered cursor. An
//! older raw handle remains a handle to the underlying stream. Closing a reads
//! decoder invalidates the installed signature buffer, including its aliases.
//! The caller's original Read has no general Java-style close operation.
#![allow(non_snake_case)]
use super::{
    bundle_resource::{prefix, resource_traits, Result, StreamInfo},
    BundleResource, BundleResourceBase, BundleResourceError, SignatureStream,
};
use std::{
    io::{self, BufRead, BufReader, Read},
    sync::{Arc, Mutex},
};

type Stream = Box<dyn Read + Send>;

#[derive(Clone)]
struct Input(Arc<Mutex<Option<Stream>>>);
impl Input {
    fn new(input: impl Read + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(Some(Box::new(input)))))
    }
    fn close(&self) {
        let _ = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}
impl Read for Input {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed"))?
            .read(b)
    }
}

// The factory probes the stream before handing it to a reader. Discarding
// a SamInputResource before it was ever opened must leave its cursor usable.
struct DecoderInput {
    buffer: Input,
    opened: bool,
}
impl Read for DecoderInput {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.opened = true;
        self.buffer.read(b)
    }
}
impl Drop for DecoderInput {
    fn drop(&mut self) {
        if self.opened {
            self.buffer.close();
        }
    }
}

#[derive(Clone)]
pub struct InputStreamResource {
    base: BundleResourceBase,
    raw: Input,
    info: StreamInfo,
    buffered: Arc<Mutex<Option<(Input, StreamInfo)>>>,
}
impl InputStreamResource {
    const MINIMUM_STREAM_BUFFER_SIZE: usize = 64 * 1024;
    pub fn new<T: Read + Send + 'static>(
        input: T,
        name: &str,
        content_type: &str,
        format: Option<&str>,
    ) -> Result<Self> {
        Self::fromNullable(Some(input), Some(name), Some(content_type), format)
    }
    pub fn fromNullable<T: Read + Send + 'static>(
        input: Option<T>,
        name: Option<&str>,
        content_type: Option<&str>,
        format: Option<&str>,
    ) -> Result<Self> {
        let base = BundleResourceBase::fromNullable(name, content_type, format)?;
        let input =
            input.ok_or_else(|| BundleResourceError::argument("input stream cannot be null."))?;
        Ok(Self {
            base,
            raw: Input::new(input),
            info: StreamInfo::new::<T>(),
            buffered: Arc::new(Mutex::new(None)),
        })
    }
    /// Supply the description and object hash of a caller-defined stream.
    pub fn withStreamMetadata(
        input: impl Read + Send + 'static,
        name: &str,
        content_type: &str,
        format: Option<&str>,
        description: &str,
        hash: i32,
    ) -> Result<Self> {
        let mut resource = Self::new(input, name, content_type, format)?;
        resource.info = StreamInfo::named(description, hash);
        Ok(resource)
    }
}
impl BundleResource for InputStreamResource {
    fn base(&self) -> &BundleResourceBase {
        &self.base
    }
    fn resourceClass(&self) -> &'static str {
        "InputStreamResource"
    }
    fn getInputStream(&self) -> Result<Option<Box<dyn Read + Send>>> {
        let guard = self.buffered.lock().unwrap_or_else(|e| e.into_inner());
        let reader = guard.as_ref().map_or(&self.raw, |(input, _)| input);
        Ok(Some(Box::new(reader.clone())))
    }
    fn getDecoderInputStream(&self) -> Result<Option<Box<dyn Read + Send>>> {
        let guard = self.buffered.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((buffer, _)) = guard.as_ref() {
            Ok(Some(Box::new(DecoderInput {
                buffer: buffer.clone(),
                opened: false,
            })))
        } else {
            Ok(Some(Box::new(self.raw.clone())))
        }
    }
    fn getSignatureStream(&self, len: i32) -> Result<SignatureStream> {
        if len <= 0 {
            return Err(BundleResourceError::argument(
                "signatureProbeLength must be > 0",
            ));
        }
        let mut guard = self.buffered.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return Err(BundleResourceError::new(
                "java.lang.IllegalStateException",
                "Only one SignatureStream stream can be created for an InputStream resource",
            ));
        }
        let mut bytes = prefix(len)?;
        let mut buffered = BufReader::with_capacity(
            bytes.len().max(Self::MINIMUM_STREAM_BUFFER_SIZE),
            self.raw.clone(),
        );
        let result = buffered.fill_buf().map(|peek| {
            let n = peek.len().min(bytes.len());
            bytes[..n].copy_from_slice(&peek[..n]);
        });
        // HTSJDK installs the buffer before reading. A failed read also
        // counts as an attempt and the stream cannot be probed again.
        *guard = Some((Input::new(buffered), StreamInfo::new::<BufReader<Input>>()));
        result.map_err(|e| {
            BundleResourceError::io(
                format!(
                    "Error during signature probing on {} with prefix size {len}",
                    self.getDisplayName()
                ),
                e,
            )
        })?;
        Ok(SignatureStream::new(len, bytes))
    }
    fn hasInputType(&self) -> bool {
        true
    }
    fn streamIdentity(&self) -> Option<u64> {
        Some(self.info.id)
    }
    fn hashCode(&self) -> i32 {
        let guard = self.buffered.lock().unwrap_or_else(|e| e.into_inner());
        let hash = guard.as_ref().map_or(self.info.hash, |(_, info)| info.hash);
        self.base.hashCode().wrapping_mul(31).wrapping_add(hash)
    }
    fn toString(&self) -> String {
        format!(
            "{}: {}",
            self.base.describe(self.resourceClass()),
            self.info.text
        )
    }
}
resource_traits!(InputStreamResource);
