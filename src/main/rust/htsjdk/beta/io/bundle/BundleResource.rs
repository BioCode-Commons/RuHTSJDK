//! Inputs and outputs carried by an HTSJDK bundle. Path getters open fresh
//! streams. Stream resources return handles sharing the original cursor.
#![allow(non_snake_case)]
use super::{BundleResourceBase, SignatureStream};
use crate::htsjdk::{
    io::{HtsPathError, IOPath},
    samtools::seekablestream::SeekableStream,
    utils::ValidationError,
};
use std::{
    error::Error,
    fmt,
    hash::{Hash, Hasher},
    io::{self, Read, Write},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Debug)]
pub struct BundleResourceError {
    class: &'static str,
    message: Option<String>,
    cause: Option<Box<dyn Error + Send + Sync>>,
}
impl BundleResourceError {
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self::withOptionalMessage(class, Some(message.into()))
    }
    pub(crate) fn withOptionalMessage(class: &'static str, message: Option<String>) -> Self {
        Self {
            class,
            message,
            cause: None,
        }
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> &str {
        self.getMessageOrNull().unwrap_or_default()
    }
    /// Preserve the distinction between a missing Java message and an empty string.
    pub fn getMessageOrNull(&self) -> Option<&str> {
        self.message.as_deref()
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|e| e as &(dyn Error + 'static))
    }
    pub(super) fn argument_with_cause(message: String, cause: Self) -> Self {
        Self {
            class: "java.lang.IllegalArgumentException",
            message: Some(message),
            cause: Some(Box::new(cause)),
        }
    }
    pub(super) fn argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }
    /// BufferedReader.lines wraps failures raised during iteration in
    /// UncheckedIOException, including the original exception as its cause.
    pub(crate) fn unchecked_io(
        cause_class: &'static str,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            class: "java.io.UncheckedIOException",
            message: Some(format!("{cause_class}: {cause}")),
            cause: Some(Box::new(cause)),
        }
    }
    pub(crate) fn io(message: impl Into<String>, cause: io::Error) -> Self {
        Self {
            class: "htsjdk.beta.exception.HtsjdkIOException",
            message: Some(message.into()),
            cause: Some(Box::new(cause)),
        }
    }
}
impl fmt::Display for BundleResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage())
    }
}
impl Error for BundleResourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.getCause()
    }
}
impl From<ValidationError> for BundleResourceError {
    fn from(e: ValidationError) -> Self {
        Self::new(e.className(), e.to_string())
    }
}
impl From<HtsPathError> for BundleResourceError {
    fn from(e: HtsPathError) -> Self {
        Self {
            class: e.className(),
            message: Some(e.to_string()),
            cause: e
                .source()
                .and_then(|c| c.downcast_ref::<io::Error>())
                .map(|e| {
                    Box::new(io::Error::new(e.kind(), e.to_string()))
                        as Box<dyn Error + Send + Sync>
                }),
        }
    }
}
pub(super) type Result<T> = std::result::Result<T, BundleResourceError>;

pub trait BundleResource: Send + Sync + fmt::Debug + fmt::Display {
    fn base(&self) -> &BundleResourceBase;
    fn resourceClass(&self) -> &'static str;
    fn getDisplayName(&self) -> &str {
        self.base().getDisplayName()
    }
    fn getContentType(&self) -> &str {
        self.base().getContentType()
    }
    fn getFileFormat(&self) -> Option<&str> {
        self.base().getFileFormat()
    }
    fn getIOPath(&self) -> Option<&dyn IOPath> {
        None
    }
    fn getInputStream(&self) -> Result<Option<Box<dyn Read + Send>>> {
        Ok(None)
    }
    /// Stream transferred to a reads decoder. Ordinary handles returned by
    /// getInputStream are aliases and do not own the shared cursor's lifetime.
    #[doc(hidden)]
    fn getDecoderInputStream(&self) -> Result<Option<Box<dyn Read + Send>>> {
        self.getInputStream()
    }
    fn getOutputStream(&self) -> Result<Option<Box<dyn Write + Send>>> {
        Ok(None)
    }
    fn getSeekableStream(&self) -> Result<Option<Box<dyn SeekableStream + Send>>> {
        Ok(None)
    }
    fn getSignatureStream(&self, signatureProbeLength: i32) -> Result<SignatureStream>;
    fn hasInputType(&self) -> bool {
        false
    }
    fn hasOutputType(&self) -> bool {
        false
    }
    fn hasSeekableStream(&self) -> bool {
        false
    }
    fn toString(&self) -> String {
        self.base().describe(self.resourceClass())
    }
    #[doc(hidden)]
    fn streamIdentity(&self) -> Option<u64> {
        None
    }
    fn equals(&self, other: &dyn BundleResource) -> bool {
        self.resourceClass() == other.resourceClass()
            && self.base() == other.base()
            && self.streamIdentity() == other.streamIdentity()
    }
    fn hashCode(&self) -> i32 {
        self.base().hashCode()
    }
}
impl PartialEq for dyn BundleResource + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.equals(other)
    }
}
impl Eq for dyn BundleResource + '_ {}
impl Hash for dyn BundleResource + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(self.base(), state);
    }
}

macro_rules! resource_traits {
    ($t:ty) => {
        impl std::fmt::Display for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.toString())
            }
        }
        impl std::fmt::Debug for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(self, f)
            }
        }
        impl PartialEq for $t {
            fn eq(&self, other: &Self) -> bool {
                self.equals(other)
            }
        }
        impl Eq for $t {}
        impl std::hash::Hash for $t {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                std::hash::Hash::hash(self.base(), state);
            }
        }
    };
}
pub(super) use resource_traits;

// Stream identity is process-local. Use an opaque number rather than exposing
// the address of a Rust allocation in descriptions or hash codes.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
#[derive(Clone)]
pub(super) struct StreamInfo {
    pub id: u64,
    pub text: String,
    pub hash: i32,
}
impl StreamInfo {
    pub(super) fn new<T>() -> Self {
        let id = next_id();
        Self {
            id,
            text: format!("{}@{id:x}", std::any::type_name::<T>()),
            hash: id as i32,
        }
    }
    pub(super) fn named(text: &str, hash: i32) -> Self {
        Self {
            id: next_id(),
            text: text.into(),
            hash,
        }
    }
}
pub(super) fn prefix(len: i32) -> Result<Vec<u8>> {
    if len < 0 {
        return Err(BundleResourceError::new(
            "java.lang.NegativeArraySizeException",
            len.to_string(),
        ));
    }
    if len > i32::MAX - 8 {
        return Err(BundleResourceError::new(
            "java.lang.OutOfMemoryError",
            "Requested array size exceeds VM limit",
        ));
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(len as usize)
        .map_err(|e| BundleResourceError::new("java.lang.OutOfMemoryError", e.to_string()))?;
    buf.resize(len as usize, 0);
    Ok(buf)
}
