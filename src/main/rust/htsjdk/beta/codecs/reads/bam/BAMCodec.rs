//! Common BAM version, extension and format metadata.
#![allow(non_snake_case)]

use crate::htsjdk::{
    beta::{
        io::bundle::BundleResourceError,
        plugin::{reads::ReadsFormats, HtsVersion},
    },
    io::IOPath,
    samtools::util::FileExtensions,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct BAMCodec;
impl BAMCodec {
    pub const BAM_DEFAULT_VERSION: HtsVersion = HtsVersion::new(1, 0, 0);
    pub fn getFileFormat(&self) -> &'static str {
        ReadsFormats::BAM
    }
    pub fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, BundleResourceError> {
        Ok(path.hasExtension(FileExtensions::BAM)?)
    }
}
