//! Retained SAM encoder bundle, display name and options.
#![allow(non_snake_case)]

use crate::htsjdk::beta::{
    io::bundle::{Bundle, BundleResourceError, BundleResourceType},
    plugin::reads::{ReadsEncoderOptions, ReadsFormats},
};

pub struct SAMEncoder {
    bundle: Bundle,
    options: ReadsEncoderOptions,
    name: String,
}
impl SAMEncoder {
    pub fn new(
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
    ) -> Result<Self, BundleResourceError> {
        let name = bundle
            .getOrThrow(BundleResourceType::CT_ALIGNED_READS)?
            .getDisplayName()
            .to_owned();
        Ok(Self {
            bundle: bundle.clone(),
            options: options.clone(),
            name,
        })
    }
    pub fn getFileFormat(&self) -> &'static str {
        ReadsFormats::SAM
    }
    pub fn getDisplayName(&self) -> &str {
        &self.name
    }
    pub fn getOutputBundle(&self) -> &Bundle {
        &self.bundle
    }
    pub fn getReadsEncoderOptions(&self) -> &ReadsEncoderOptions {
        &self.options
    }
}
