//! Native representation of the HTSJDK plugin exception hierarchy.
#![allow(non_snake_case)]

use super::{HtsjdkIOException, HtsjdkPluginException, HtsjdkUnsupportedOperationException};
use std::{error::Error, fmt};

type Cause = Box<dyn Error + Send + Sync>;

/// Carries the runtime class through conversion to the common error type.
#[derive(Debug)]
pub struct HtsjdkException {
    kind: &'static str,
    message: Option<String>,
    cause: Option<Cause>,
}

impl HtsjdkException {
    pub fn new(message: impl Into<String>) -> Self {
        Self::withMessage(message)
    }
    pub fn withMessage(message: impl Into<String>) -> Self {
        Self::withOptionalMessageAndCause(Some(&message.into()), None)
    }
    pub fn withMessageAndCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::withOptionalMessageAndCause(Some(&message.into()), Some(Box::new(cause)))
    }
    pub fn withOptionalMessageAndCause(message: Option<&str>, cause: Option<Cause>) -> Self {
        Self {
            kind: "htsjdk.beta.exception.HtsjdkException",
            message: message.map(str::to_owned),
            cause,
        }
    }
    pub fn withCause(cause: impl Error + Send + Sync + 'static) -> Self {
        Self::withOptionalCause(Some(Box::new(cause)))
    }
    /// A cause-only constructor takes a snapshot of the cause's full diagnostic.
    pub fn withOptionalCause(cause: Option<Cause>) -> Self {
        let message = cause.as_deref().map(cause_text);
        Self {
            kind: "htsjdk.beta.exception.HtsjdkException",
            message,
            cause,
        }
    }
    pub(super) fn with_class(mut self, kind: &'static str) -> Self {
        self.kind = kind;
        self
    }
    pub fn getClassName(&self) -> &'static str {
        self.kind
    }
    pub fn getMessage(&self) -> Option<&str> {
        self.message.as_deref()
    }
    pub fn getCause(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|c| c as &(dyn Error + 'static))
    }
    pub fn toString(&self) -> String {
        match &self.message {
            Some(m) => format!("{}: {m}", self.kind),
            None => self.kind.to_owned(),
        }
    }
}
fn cause_text(cause: &(dyn Error + Send + Sync + 'static)) -> String {
    macro_rules! known {
        ($($t:ty),*) => { $(if let Some(e)=cause.downcast_ref::<$t>() {
            return e.toString()
        })* }
    }
    known!(
        HtsjdkException,
        HtsjdkIOException,
        HtsjdkPluginException,
        HtsjdkUnsupportedOperationException,
        crate::htsjdk::samtools::SAMException,
        crate::htsjdk::samtools::util::RuntimeIOException,
        crate::htsjdk::tribble::TribbleException
    );
    if cause.is::<std::io::Error>() {
        return format!("java.io.IOException: {cause}");
    }
    cause.to_string()
}
impl fmt::Display for HtsjdkException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().unwrap_or(self.kind))
    }
}
impl Error for HtsjdkException {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.getCause()
    }
}

macro_rules! subtype {
    ($name:ident,$parent:ident) => {
        #[derive(Debug)]
        pub struct $name(pub(super) $parent);
        impl $name {
            pub(super) const CLASS: &'static str =
                concat!("htsjdk.beta.exception.", stringify!($name));
            pub fn new(message: impl Into<String>) -> Self {
                Self::withMessage(message)
            }
            pub fn withMessage(message: impl Into<String>) -> Self {
                Self::from_base(HtsjdkException::withMessage(message))
            }
            pub fn withOptionalMessage(message: Option<&str>) -> Self {
                Self::from_base(HtsjdkException::withOptionalMessageAndCause(message, None))
            }
        }
        impl std::ops::Deref for $name {
            type Target = $parent;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }
        impl From<$name> for $parent {
            fn from(e: $name) -> $parent {
                e.0
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.0, f)
            }
        }
        impl std::error::Error for $name {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                self.getCause()
            }
        }
    };
}
pub(super) use subtype;
