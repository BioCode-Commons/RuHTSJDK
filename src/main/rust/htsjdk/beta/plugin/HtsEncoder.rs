//! Shared metadata, record writing and lifecycle contract for HTS encoders.
#![allow(non_snake_case)]

use super::{HtsHeader, HtsRecord, HtsVersion};
use crate::htsjdk::beta::io::bundle::BundleResourceError;
use std::sync::Arc;

pub trait HtsEncoder<H: HtsHeader, R: HtsRecord> {
    fn getFileFormat(&self) -> &str;
    fn getVersion(&self) -> HtsVersion;
    fn getDisplayName(&self) -> &str;
    fn setHeader(&mut self, header: Arc<H>) -> Result<(), BundleResourceError>;
    fn write(&mut self, record: R) -> Result<(), BundleResourceError>;
    fn close(&mut self) -> Result<(), BundleResourceError>;
}
