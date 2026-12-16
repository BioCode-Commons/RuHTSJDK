//! Retained BAM encoder bundle, display name and options.
#![allow(non_snake_case)]

use crate::htsjdk::beta::{
    io::bundle::{Bundle, BundleResourceError, BundleResourceType},
    plugin::reads::{ReadsEncoderOptions, ReadsFormats},
};

pub struct BAMEncoder {
    bundle: Bundle,
    options: ReadsEncoderOptions,
    name: String,
}
impl BAMEncoder {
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
        ReadsFormats::BAM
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
