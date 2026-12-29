/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Errors with an optional diagnostic and an optional nested cause.
//!
//! Native callers can use `Error::source` to walk the cause chain. Passing
//! an explicit message preserves it independently of the cause's display text.
//! Rust `Display` emits the diagnostic used by I/O clients. `toString()`
//! returns the Java exception class name followed by the diagnostic, if any.
#![allow(non_snake_case)]
use super::util::BinaryCodec;
use crate::throwable::throwable;
use std::{error::Error, fmt};

pub(super) fn qualified(class: &str, message: Option<&str>) -> String {
    match message {
        Some(message) => format!("{class}: {message}"),
        None => class.to_owned(),
    }
}

// Throwable(Throwable) captures the cause's Java toString() at construction,
// including the class name even when the original message is null.
fn cause_description(cause: &(dyn Error + 'static)) -> String {
    match (throwable(cause), cause.downcast_ref()) {
        (Some(thrown), _) => thrown.toString(),
        (None, Some(e)) => format!("java.io.IOException: {}", super::util::IOUtil::osReason(e)),
        // A third-party Rust error need not have a corresponding Java class.
        (None, None) => cause.to_string(),
    }
}

#[derive(Debug, Default)]
pub struct SAMException {
    class_name: Option<&'static str>,
    message: Option<String>,
    cause: Option<Box<dyn Error + Send + Sync>>,
}
impl SAMException {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn withMessage(message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            cause: None,
            ..Self::default()
        }
    }
    pub fn withCause(cause: impl Error + Send + Sync + 'static) -> Self {
        Self::withMessageAndCause(cause_description(&cause), cause)
    }
    /// An unchecked exception that a method lets pass: its class and its message. It stays behind
    /// this one with its cause. An `IOException` is wrapped.
    pub(super) fn passing(error: std::io::Error) -> Self {
        let known = BinaryCodec::read_exception(&error);
        let Some((class, message)) = known.map(|e| (e.className(), e.getMessage())) else {
            return Self::withCause(error);
        };
        Self {
            class_name: Some(class),
            message,
            cause: Some(Box::new(error)),
        }
    }
    /// Nullable form of the cause-only constructor.
    pub fn withOptionalCause(cause: Option<Box<dyn Error + Send + Sync>>) -> Self {
        let message = cause.as_deref().map(|e| cause_description(e));
        Self {
            message,
            cause,
            ..Self::default()
        }
    }
    /// An explicitly null message stays null even when a cause is present.
    pub fn withOptionalMessageAndCause(
        message: Option<&str>,
        cause: Option<Box<dyn Error + Send + Sync>>,
    ) -> Self {
        Self {
            message: message.map(str::to_owned),
            cause,
            ..Self::default()
        }
    }
    /// Retain the Java exception class for operations unavailable on
    /// a source, independently of the human-readable diagnostic.
    pub(crate) fn unsupportedOperation(message: impl Into<String>) -> Self {
        Self {
            class_name: Some("java.lang.UnsupportedOperationException"),
            message: Some(message.into()),
            ..Self::default()
        }
    }
    /// An unchecked exception with no detail message.
    pub(crate) fn classOnly(class: &'static str) -> Self {
        Self {
            class_name: Some(class),
            ..Self::default()
        }
    }
    /// An unchecked exception of another package, thrown through a reader.
    pub(crate) fn withClassName(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class_name: Some(class),
            message: Some(message.into()),
            ..Self::default()
        }
    }
    pub(crate) fn ofClass(self, class: &'static str) -> Self {
        Self {
            class_name: Some(class),
            ..self
        }
    }
    pub(crate) fn illegalArgument(message: impl Into<String>) -> Self {
        Self {
            class_name: Some("java.lang.IllegalArgumentException"),
            message: Some(message.into()),
            ..Self::default()
        }
    }
    pub(crate) fn nullPointer(message: impl Into<String>) -> Self {
        Self {
            class_name: Some("java.lang.NullPointerException"),
            message: Some(message.into()),
            ..Self::default()
        }
    }
    pub fn getClassName(&self) -> &'static str {
        self.class_name.unwrap_or("htsjdk.samtools.SAMException")
    }
    /// The class, if it is not the one of the Rust type.
    pub(super) fn foreign_class(&self) -> Option<&'static str> {
        self.class_name
    }
    /// Whether `catch (SAMException e)` takes it. Other unchecked exceptions and errors of a
    /// reader have this Rust type too.
    pub(crate) fn is_sam_exception(&self) -> bool {
        matches!(
            self.getClassName(),
            "htsjdk.samtools.SAMException"
                | "htsjdk.samtools.SAMFormatException"
                | "htsjdk.samtools.FileTruncatedException"
                | "htsjdk.samtools.cram.CRAMException"
                | "htsjdk.samtools.util.RuntimeEOFException"
                | "htsjdk.samtools.util.RuntimeIOException"
        )
    }
    pub fn toString(&self) -> String {
        qualified(self.getClassName(), self.getMessage())
    }
    pub fn withMessageAndCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self {
            message: Some(message.into()),
            cause: Some(Box::new(cause)),
            ..Self::default()
        }
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.source()
    }
}
impl fmt::Display for SAMException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let class = || {
            let name = self.class_name.unwrap_or("SAMException");
            name.rsplit('.').next().unwrap_or(name)
        };
        f.write_str(self.getMessage().unwrap_or_else(class))
    }
}
impl Error for SAMException {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|c| c as &(dyn Error + 'static))
    }
}

// The corresponding Java classes have identical constructors. Keep distinct
// types so that io::Error payloads can be downcast without parsing text.
macro_rules! native_exception {
    ($name:ident) => {
        #[derive(Debug, Default)]
        pub struct $name($crate::htsjdk::samtools::SAMException);
        #[allow(non_snake_case)]
        impl $name {
            pub fn new() -> Self {
                Self::default()
            }
            pub fn withMessage(message: impl Into<String>) -> Self {
                Self($crate::htsjdk::samtools::SAMException::withMessage(message))
            }
            pub fn withCause(cause: impl std::error::Error + Send + Sync + 'static) -> Self {
                Self($crate::htsjdk::samtools::SAMException::withCause(cause))
            }
            pub fn withOptionalCause(
                cause: Option<Box<dyn std::error::Error + Send + Sync>>,
            ) -> Self {
                Self($crate::htsjdk::samtools::SAMException::withOptionalCause(
                    cause,
                ))
            }
            pub fn withMessageAndCause(
                message: impl Into<String>,
                cause: impl std::error::Error + Send + Sync + 'static,
            ) -> Self {
                Self($crate::htsjdk::samtools::SAMException::withMessageAndCause(
                    message, cause,
                ))
            }
            pub fn withOptionalMessageAndCause(
                message: Option<&str>,
                cause: Option<Box<dyn std::error::Error + Send + Sync>>,
            ) -> Self {
                Self(
                    $crate::htsjdk::samtools::SAMException::withOptionalMessageAndCause(
                        message, cause,
                    ),
                )
            }
            pub fn getClassName(&self) -> &'static str {
                if let Some(class) = self.0.foreign_class() {
                    return class;
                }
                match stringify!($name) {
                    "CRAMException" => concat!("htsjdk.samtools.cram.", stringify!($name)),
                    "HtsgetMalformedResponseException" => {
                        concat!("htsjdk.samtools.util.htsget.", stringify!($name))
                    }
                    "RuntimeScriptException" | "RuntimeIOException" | "RuntimeEOFException" => {
                        concat!("htsjdk.samtools.util.", stringify!($name))
                    }
                    _ => concat!("htsjdk.samtools.", stringify!($name)),
                }
            }
            pub fn toString(&self) -> String {
                $crate::htsjdk::samtools::sam_exception::qualified(
                    self.getClassName(),
                    self.getMessage(),
                )
            }
            pub fn getMessage(&self) -> Option<&str> {
                self.0.getMessage()
            }
            pub fn getCause(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.0.getCause()
            }
        }
        /// The same exception, with its class and cause, for a caller of either type.
        impl From<$name> for $crate::htsjdk::samtools::SAMException {
            fn from(exception: $name) -> Self {
                let class = exception.getClassName();
                exception.0.ofClass(class)
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.getMessage().unwrap_or(stringify!($name)))
            }
        }
        impl std::error::Error for $name {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.getCause()
            }
        }
    };
}
pub(super) use native_exception;
