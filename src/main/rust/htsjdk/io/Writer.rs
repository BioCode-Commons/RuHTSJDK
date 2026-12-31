//! HTSJDK 5.0.0 ordered item writer and typed asynchronous failures.
#![allow(non_snake_case)]
use std::{fmt, io, sync::Arc};

/// A typed failure preserves the distinction between an absent message and
/// an empty one, as well as the original failure behind asynchronous tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriterError {
    class: &'static str,
    message: Option<String>,
    cause: Option<Arc<WriterError>>,
}
impl WriterError {
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: Some(message.into()),
            cause: None,
        }
    }
    pub fn withoutMessage(class: &'static str) -> Self {
        Self {
            class,
            message: None,
            cause: None,
        }
    }
    pub fn withCause(class: &'static str, message: impl Into<String>, cause: Self) -> Self {
        Self {
            class,
            message: Some(message.into()),
            cause: Some(Arc::new(cause)),
        }
    }
    pub fn className(&self) -> &'static str {
        self.class
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
    pub fn getCause(&self) -> Option<&Self> {
        self.cause.as_deref()
    }
    /// JDK 17 ForkJoinTask recreates a worker's exception when a different
    /// thread calls get(). Prefer the public Throwable constructor. With
    /// only a no-arg constructor the copied exception has no message.
    /// Keep opaque caller-defined failures intact.
    pub(super) fn into_relayed_failure(self) -> Self {
        let message = match self.class {
            "java.lang.IllegalArgumentException"
            | "java.lang.IllegalStateException"
            | "java.lang.RuntimeException"
            | "java.lang.UnsupportedOperationException"
            | "htsjdk.samtools.SAMException"
            | "htsjdk.samtools.util.RuntimeIOException" => Some(self.qualifiedMessage()),
            "java.lang.NullPointerException"
            | "java.lang.IndexOutOfBoundsException"
            | "java.lang.NumberFormatException" => None,
            _ => return self,
        };
        Self {
            class: self.class,
            message,
            cause: Some(Arc::new(self)),
        }
    }
    pub fn qualifiedMessage(&self) -> String {
        self.message.as_ref().map_or_else(
            || self.class.into(),
            |text| format!("{}: {text}", self.class),
        )
    }
}
impl fmt::Display for WriterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.class))
    }
}
impl std::error::Error for WriterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.getCause().map(|e| e as &dyn std::error::Error)
    }
}
impl From<io::Error> for WriterError {
    fn from(e: io::Error) -> Self {
        Self::new("java.io.IOException", e.to_string())
    }
}

/// Object-safe forwarding for writers that customize the generic bulk method.
#[doc(hidden)]
pub trait WriterBatch<A> {
    fn writeBatchErased(&mut self, items: &mut dyn Iterator<Item = A>) -> Result<(), WriterError>;
}

impl<A, W: Writer<A>> WriterBatch<A> for W {
    fn writeBatchErased(&mut self, items: &mut dyn Iterator<Item = A>) -> Result<(), WriterError> {
        self.writeAll(items)
    }
}

/// Write one item or an iterable in encounter order. Implementors may be
/// synchronous. The Send requirement applies when attaching to a pool.
pub trait Writer<A>: WriterBatch<A> {
    fn write(&mut self, item: A) -> Result<(), WriterError>;
    fn writeAll(&mut self, items: impl IntoIterator<Item = A>) -> Result<(), WriterError>
    where
        Self: Sized,
    {
        for item in items {
            self.write(item)?;
        }
        Ok(())
    }
    fn close(&mut self) -> Result<(), WriterError>;
}
impl<A, W: Writer<A> + ?Sized> Writer<A> for Box<W> {
    fn write(&mut self, item: A) -> Result<(), WriterError> {
        (**self).write(item)
    }
    fn writeAll(&mut self, items: impl IntoIterator<Item = A>) -> Result<(), WriterError> {
        WriterBatch::writeBatchErased(&mut **self, &mut items.into_iter())
    }
    fn close(&mut self) -> Result<(), WriterError> {
        (**self).close()
    }
}
