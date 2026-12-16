//! Failure reported by a format plugin.
#![allow(non_snake_case)]
use super::{htsjdk_exception::subtype, HtsjdkException};

subtype!(HtsjdkPluginException, HtsjdkException);
impl HtsjdkPluginException {
    fn from_base(e: HtsjdkException) -> Self {
        Self(e.with_class(Self::CLASS))
    }
}
