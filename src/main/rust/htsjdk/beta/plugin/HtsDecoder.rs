//! Shared metadata, query and lifecycle contract for HTS decoders.
#![allow(non_snake_case)]

use super::{
    interval::{HtsQuery, HtsQueryError},
    HtsHeader, HtsRecord, HtsVersion,
};
use crate::htsjdk::beta::io::bundle::BundleResourceError;

impl From<HtsQueryError> for BundleResourceError {
    fn from(error: HtsQueryError) -> Self {
        Self::new(error.className(), error.getMessage().unwrap_or_default())
    }
}

pub trait HtsDecoder<H: HtsHeader, R: HtsRecord>: HtsQuery<R, Error = BundleResourceError> {
    fn getFileFormat(&self) -> &str;
    fn getVersion(&self) -> HtsVersion;
    fn getDisplayName(&self) -> &str;
    /// Some reference formats can be opened without a sequence dictionary.
    fn getHeader(&self) -> Option<&H>;
    fn close(&mut self) -> Result<(), BundleResourceError>;
}
