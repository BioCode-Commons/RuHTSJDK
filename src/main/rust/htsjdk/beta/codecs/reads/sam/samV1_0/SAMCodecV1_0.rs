//! Version 1.0.0 SAM codec with typed and erased constructors.
#![allow(non_snake_case)]

use super::{SAMDecoderV1_0, SAMEncoderV1_0};
use crate::htsjdk::{
    beta::{
        codecs::reads::{sam::SAMCodec, ReadsCodecUtils},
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
pub struct SAMCodecV1_0;
impl SAMCodecV1_0 {
    pub const VERSION_1: HtsVersion = HtsVersion::new(1, 0, 0);
    pub const fn new() -> Self {
        Self
    }
    pub fn getDecoder(
        &self,
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<SAMDecoderV1_0, Error> {
        SAMDecoderV1_0::new(bundle, options)
    }
    pub fn getEncoder(
        &self,
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
    ) -> Result<SAMEncoderV1_0, Error> {
        SAMEncoderV1_0::new(bundle, options)
    }
}
impl Upgradeable for SAMCodecV1_0 {
    fn runVersionUpgrade(&mut self, _source: &HtsVersion, _target: &HtsVersion) -> bool {
        false
    }
}
impl HtsCodec<ReadsDecoderOptions, ReadsEncoderOptions> for SAMCodecV1_0 {
    type Decoder = dyn ReadsDecoder;
    type Encoder = dyn ReadsEncoder;
    fn getContentType(&self) -> HtsContentType {
        self.readsContentType()
    }
    fn getVersion(&self) -> HtsVersion {
        Self::VERSION_1
    }
    fn getFileFormat(&self) -> &str {
        SAMCodec.getFileFormat()
    }
    fn className(&self) -> &'static str {
        "htsjdk.beta.codecs.reads.sam.samV1_0.SAMCodecV1_0"
    }
    fn ownsURI(&self, path: &dyn IOPath) -> bool {
        SAMCodec.ownsURI(path)
    }
    fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        SAMCodec.canDecodeURI(path)
    }
    fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
    ) -> Result<bool, Error> {
        SAMCodec.canDecodeSignature(stream, source)
    }
    fn getSignatureLength(&self) -> i32 {
        SAMCodec.getSignatureLength()
    }
    fn getSignatureProbeLength(&self) -> i32 {
        SAMCodec.getSignatureProbeLength()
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
            "Version upgrade not yet implemented",
        ))
    }
}
