//! CRAM 3.1 codec with an exact six-byte version signature.
#![allow(non_snake_case)]

use super::{CRAMDecoderV3_1, CRAMEncoderV3_1};
use crate::htsjdk::{
    beta::{
        codecs::reads::{cram::CRAMCodec, ReadsCodecUtils},
        io::bundle::{Bundle, BundleResourceError as Error, SignatureStream},
        plugin::{
            reads::{
                ReadsCodec, ReadsDecoder, ReadsDecoderOptions, ReadsEncoder, ReadsEncoderOptions,
            },
            HtsCodec, HtsContentType, HtsVersion, Upgradeable,
        },
    },
    io::IOPath,
};

#[derive(Debug, Default, Clone, Copy)]
pub struct CRAMCodecV3_1;
impl CRAMCodecV3_1 {
    pub const VERSION_3_1: HtsVersion = HtsVersion::new(3, 1, 0);
    pub const fn new() -> Self {
        Self
    }
    pub fn getSignatureString(&self) -> &'static str {
        "CRAM\x03\x01"
    }
    pub fn getDecoder(
        &self,
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<CRAMDecoderV3_1, Error> {
        CRAMDecoderV3_1::new(bundle, options)
    }
    pub fn getEncoder(
        &self,
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
    ) -> Result<CRAMEncoderV3_1, Error> {
        CRAMEncoderV3_1::new(bundle, options)
    }
}
impl Upgradeable for CRAMCodecV3_1 {
    fn runVersionUpgrade(&mut self, _source: &HtsVersion, _target: &HtsVersion) -> bool {
        false
    }
}
impl HtsCodec<ReadsDecoderOptions, ReadsEncoderOptions> for CRAMCodecV3_1 {
    type Decoder = dyn ReadsDecoder;
    type Encoder = dyn ReadsEncoder;
    fn getContentType(&self) -> HtsContentType {
        self.readsContentType()
    }
    fn getVersion(&self) -> HtsVersion {
        Self::VERSION_3_1
    }
    fn getFileFormat(&self) -> &str {
        CRAMCodec.getFileFormat()
    }
    fn className(&self) -> &'static str {
        "htsjdk.beta.codecs.reads.cram.cramV3_1.CRAMCodecV3_1"
    }
    fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        CRAMCodec.canDecodeURI(path)
    }
    fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
    ) -> Result<bool, Error> {
        CRAMCodec.canDecodeSignature(stream, source, self.getSignatureString())
    }
    fn getSignatureLength(&self) -> i32 {
        self.getSignatureString().len() as i32
    }
    fn getDecoder(
        &self,
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<Box<Self::Decoder>, Error> {
        Ok(Box::new(Self::getDecoder(self, bundle, options)?))
    }
    fn getEncoder(
        &self,
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
    ) -> Result<Box<Self::Encoder>, Error> {
        Ok(Box::new(Self::getEncoder(self, bundle, options)?))
    }
    fn tryRunVersionUpgrade(
        &mut self,
        _source: &HtsVersion,
        _target: &HtsVersion,
    ) -> Result<bool, Error> {
        Err(ReadsCodecUtils::unsupported(
            "Version upgrade not implemented",
        ))
    }
}
