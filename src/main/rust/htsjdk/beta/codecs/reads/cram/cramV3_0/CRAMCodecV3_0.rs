//! CRAM 3.0 codec with an exact six-byte version signature.
#![allow(non_snake_case)]

use super::{CRAMDecoderV3_0, CRAMEncoderV3_0};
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
pub struct CRAMCodecV3_0;
impl CRAMCodecV3_0 {
    pub const VERSION_3_0: HtsVersion = HtsVersion::new(3, 0, 0);
    pub const fn new() -> Self {
        Self
    }
    pub fn getSignatureString(&self) -> &'static str {
        "CRAM\x03\x00"
    }
    pub fn getDecoder(
        &self,
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<CRAMDecoderV3_0, Error> {
        CRAMDecoderV3_0::new(bundle, options)
    }
    pub fn getEncoder(
        &self,
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
    ) -> Result<CRAMEncoderV3_0, Error> {
        CRAMEncoderV3_0::new(bundle, options)
    }
}
impl Upgradeable for CRAMCodecV3_0 {
    fn runVersionUpgrade(&mut self, _source: &HtsVersion, _target: &HtsVersion) -> bool {
        false
    }
}
impl HtsCodec<ReadsDecoderOptions, ReadsEncoderOptions> for CRAMCodecV3_0 {
    type Decoder = dyn ReadsDecoder;
    type Encoder = dyn ReadsEncoder;
    fn getContentType(&self) -> HtsContentType {
        self.readsContentType()
    }
    fn getVersion(&self) -> HtsVersion {
        Self::VERSION_3_0
    }
    fn getFileFormat(&self) -> &str {
        CRAMCodec.getFileFormat()
    }
    fn className(&self) -> &'static str {
        "htsjdk.beta.codecs.reads.cram.cramV3_0.CRAMCodecV3_0"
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
