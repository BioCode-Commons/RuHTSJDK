//! I/O error with a preserved native cause.
#![allow(non_snake_case)]
use super::{htsjdk_exception::subtype, HtsjdkException};
use std::error::Error;

subtype!(HtsjdkIOException, HtsjdkException);
impl HtsjdkIOException {
    fn from_base(e: HtsjdkException) -> Self {
        Self(e.with_class(Self::CLASS))
    }
    pub fn withMessageAndCause(
        message: impl Into<String>,
        cause: impl Error + Send + Sync + 'static,
    ) -> Self {
        Self::from_base(HtsjdkException::withMessageAndCause(message, cause))
    }
    pub fn withOptionalMessageAndCause(
        message: Option<&str>,
        cause: Option<Box<dyn Error + Send + Sync>>,
    ) -> Self {
        Self::from_base(HtsjdkException::withOptionalMessageAndCause(message, cause))
    }
    pub fn withCause(cause: impl Error + Send + Sync + 'static) -> Self {
        Self::from_base(HtsjdkException::withCause(cause))
    }
    pub fn withOptionalCause(cause: Option<Box<dyn Error + Send + Sync>>) -> Self {
        Self::from_base(HtsjdkException::withOptionalCause(cause))
    }
}
impl From<std::io::Error> for HtsjdkIOException {
    fn from(e: std::io::Error) -> Self {
        Self::withCause(e)
    }
}
