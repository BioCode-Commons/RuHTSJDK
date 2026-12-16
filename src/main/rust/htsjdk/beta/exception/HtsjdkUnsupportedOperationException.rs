//! A plugin does not implement the requested operation.
#![allow(non_snake_case)]
use super::{htsjdk_exception::subtype, HtsjdkException, HtsjdkPluginException};

subtype!(HtsjdkUnsupportedOperationException, HtsjdkPluginException);
impl HtsjdkUnsupportedOperationException {
    fn from_base(e: HtsjdkException) -> Self {
        Self(HtsjdkPluginException(e.with_class(Self::CLASS)))
    }
}
impl From<HtsjdkUnsupportedOperationException> for HtsjdkException {
    fn from(e: HtsjdkUnsupportedOperationException) -> Self {
        e.0.into()
    }
}
