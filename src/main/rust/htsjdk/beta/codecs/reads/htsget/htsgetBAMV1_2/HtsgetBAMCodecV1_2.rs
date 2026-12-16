//! Read-only htsget 1.2 BAM codec. Transport is opened by the decoder.
#![allow(non_snake_case)]
use super::HtsgetBAMDecoderV1_2;
use crate::htsjdk::{
    beta::{
        codecs::reads::htsget::HtsgetBAMCodec,
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType, SignatureStream},
        plugin::{
            reads::{
                ReadsCodec, ReadsDecoder, ReadsDecoderOptions, ReadsEncoder, ReadsEncoderOptions,
            },
            HtsCodec, HtsContentType, HtsVersion, Upgradeable,
        },
    },
    io::IOPath,
    samtools::util::{HttpTransport, NativeHttpTransport},
};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct HtsgetBAMCodecV1_2 {
    transport: Option<Arc<dyn HttpTransport>>,
}
impl HtsgetBAMCodecV1_2 {
    pub const fn new() -> Self {
        Self { transport: None }
    }
    pub fn withTransport(transport: Arc<dyn HttpTransport>) -> Self {
        Self {
            transport: Some(transport),
        }
    }
    pub fn handlesURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        HtsgetBAMCodec.handlesURI(path)
    }
    pub fn getDecoder(
        &self,
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<HtsgetBAMDecoderV1_2, Error> {
        let resource = bundle.getOrThrow(BundleResourceType::CT_ALIGNED_READS)?;
        if resource.getIOPath().is_none() {
            return Err(Error::new(
                "java.lang.IllegalArgumentException",
                "The reads source must be a IOPath",
            ));
        }
        HtsgetBAMDecoderV1_2::withTransport(
            bundle,
            options,
            self.transport
                .clone()
                .unwrap_or_else(|| Arc::new(NativeHttpTransport)),
        )
    }
}
impl Upgradeable for HtsgetBAMCodecV1_2 {
    fn runVersionUpgrade(&mut self, _source: &HtsVersion, _target: &HtsVersion) -> bool {
        false
    }
}
impl HtsCodec<ReadsDecoderOptions, ReadsEncoderOptions> for HtsgetBAMCodecV1_2 {
    type Decoder = dyn ReadsDecoder;
    type Encoder = dyn ReadsEncoder;
    fn getContentType(&self) -> HtsContentType {
        self.readsContentType()
    }
    fn getVersion(&self) -> HtsVersion {
        HtsgetBAMCodec.getVersion()
    }
    fn getFileFormat(&self) -> &str {
        HtsgetBAMCodec.getFileFormat()
    }
    fn className(&self) -> &'static str {
        "htsjdk.beta.codecs.reads.htsget.htsgetBAMV1_2.HtsgetBAMCodecV1_2"
    }
    fn ownsURI(&self, path: &dyn IOPath) -> bool {
        HtsgetBAMCodec.ownsURI(path)
    }
    fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        HtsgetBAMCodec.canDecodeURI(path)
    }
    fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
    ) -> Result<bool, Error> {
        Ok(HtsgetBAMCodec.canDecodeSignature(stream, source))
    }
    fn getSignatureLength(&self) -> i32 {
        HtsgetBAMCodec.getSignatureLength()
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
        _bundle: &Bundle,
        _options: &ReadsEncoderOptions,
    ) -> Result<Box<Self::Encoder>, Error> {
        Err(Error::new(
            "java.lang.IllegalArgumentException",
            "Htsget is read only - no Htsget BAM encoder component is available.",
        ))
    }
}
