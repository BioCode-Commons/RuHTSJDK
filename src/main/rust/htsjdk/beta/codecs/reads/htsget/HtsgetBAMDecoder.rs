//! Shared metadata and options retained by htsget BAM decoders.
#![allow(non_snake_case)]
use super::HtsgetBAMCodec;
use crate::htsjdk::beta::{
    io::bundle::{Bundle, BundleResourceError, BundleResourceType},
    plugin::{
        reads::{ReadsDecoderOptions, ReadsFormats},
        HtsVersion,
    },
};
pub struct HtsgetBAMDecoder {
    bundle: Bundle,
    options: ReadsDecoderOptions,
    name: String,
}
impl HtsgetBAMDecoder {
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
        ReadsFormats::HTSGET_BAM
    }
    pub fn getVersion(&self) -> HtsVersion {
        HtsgetBAMCodec::HTSGET_VERSION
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
