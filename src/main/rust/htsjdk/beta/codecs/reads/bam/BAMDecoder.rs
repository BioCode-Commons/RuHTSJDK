//! Retained BAM decoder bundle, display name and options.
#![allow(non_snake_case)]

use crate::htsjdk::beta::{
    io::bundle::{Bundle, BundleResourceError, BundleResourceType},
    plugin::reads::{ReadsDecoderOptions, ReadsFormats},
};

pub struct BAMDecoder {
    bundle: Bundle,
    options: ReadsDecoderOptions,
    name: String,
}
impl BAMDecoder {
    pub fn new(
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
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
    pub fn getInputBundle(&self) -> &Bundle {
        &self.bundle
    }
    pub fn getReadsDecoderOptions(&self) -> &ReadsDecoderOptions {
        &self.options
    }
}
