//! Scheme ownership and request format checks for remote BAM read bundles.
#![allow(non_snake_case)]

use crate::htsjdk::{
    beta::{
        io::bundle::{BundleResourceError as Error, SignatureStream},
        plugin::{reads::ReadsFormats, HtsVersion},
    },
    io::IOPath,
    samtools::{
        util::{
            htsget::{HtsgetFormat, HtsgetRequest},
            FileExtensions,
        },
        HtsgetBAMFileReader,
    },
};

#[derive(Clone, Copy, Debug, Default)]
pub struct HtsgetBAMCodec;
impl HtsgetBAMCodec {
    pub const HTSGET_VERSION: HtsVersion = HtsVersion::new(1, 2, 0);
    pub fn getVersion(&self) -> HtsVersion {
        Self::HTSGET_VERSION
    }
    pub fn getFileFormat(&self) -> &'static str {
        ReadsFormats::HTSGET_BAM
    }
    pub fn getSignatureLength(&self) -> i32 {
        0
    }
    pub fn ownsURI(&self, path: &dyn IOPath) -> bool {
        self.matchesScheme(path)
    }
    fn matchesScheme(&self, path: &dyn IOPath) -> bool {
        matches!(
            path.getScheme(),
            HtsgetBAMFileReader::HTSGET_SCHEME | "https" | "http"
        )
    }
    pub fn handlesURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        let extension = path.hasExtension(FileExtensions::BAM)?;
        let scheme = self.matchesScheme(path);
        let request = HtsgetRequest::new(path.getURI())
            .map_err(|e| Error::new(e.className(), e.getMessage().unwrap_or_default()))?;
        Ok(extension && scheme && matches!(request.getFormat(), None | Some(HtsgetFormat::BAM)))
    }
    pub fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        self.handlesURI(path)
    }
    pub fn canDecodeSignature(&self, _stream: &mut SignatureStream, _source: &str) -> bool {
        false
    }
    pub fn isQueryable(&self) -> bool {
        true
    }
    pub fn hasIndex(&self) -> bool {
        false
    }
}
