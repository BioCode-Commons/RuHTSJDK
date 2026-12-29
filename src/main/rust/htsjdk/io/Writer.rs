//! HTSJDK 5.0.0 ordered item writer and typed asynchronous failures.
#![allow(non_snake_case)]
use crate::{htsjdk::samtools::util::IOUtil, throwable::throwable};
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
    /// An exception keeps its class. Any other error is an IOException.
    fn from(e: io::Error) -> Self {
        match throwable(&e) {
            Some(known) => Self {
                class: known.className(),
                message: known.getMessage(),
                cause: None,
            },
            None => Self::new("java.io.IOException", IOUtil::osReason(&e)),
        }
    }
}

/// Write one item or an iterable in encounter order. Implementors may be
/// synchronous. The Send requirement applies when attaching to a pool.
pub trait Writer<A> {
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
    fn close(&mut self) -> Result<(), WriterError> {
        (**self).close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::SAMException;

    #[test]
    fn an_exception_in_an_io_error_keeps_its_class() {
        let class = "java.nio.file.AccessDeniedException";
        let denied = SAMException::withClassName(class, "a.fq");
        let error = WriterError::from(io::Error::new(io::ErrorKind::PermissionDenied, denied));
        assert_eq!(error, WriterError::new(class, "a.fq"));
        let error = WriterError::from(io::Error::from_raw_os_error(28));
        let expected = "java.io.IOException: No space left on device";
        assert_eq!(error.qualifiedMessage(), expected);
    }
}
