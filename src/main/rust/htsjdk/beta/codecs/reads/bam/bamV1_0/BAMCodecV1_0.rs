//! BAM 1.0 signature probing and codec construction.
#![allow(non_snake_case)]

use super::{BAMDecoderV1_0, BAMEncoderV1_0};
use crate::htsjdk::{
    beta::{
        codecs::reads::{bam::BAMCodec, ReadsCodecUtils},
        io::bundle::{Bundle, BundleResourceError as Error, SignatureStream},
        plugin::{
            reads::{
                ReadsCodec, ReadsDecoder, ReadsDecoderOptions, ReadsEncoder, ReadsEncoderOptions,
            },
            HtsCodec, HtsContentType, HtsVersion, Upgradeable,
        },
    },
    io::IOPath,
    samtools::{
        cram::io::CramInput,
        util::{BlockCompressedStreamConstants as Constants, RuntimeIOException},
        SAMFormatException, SamStreams,
    },
};
use std::io;

/// Forward mark/reset to the actual probe, including changes to its mark.
struct Probe<'a>(&'a mut SignatureStream);
impl CramInput for Probe<'_> {
    fn read_bytes(&mut self, data: &mut [u8]) -> io::Result<i32> {
        let n = data.len();
        self.0.readInto(data, 0, n)
    }
    fn mark_supported(&self) -> bool {
        self.0.markSupported()
    }
    fn mark_input(&mut self, limit: i32) -> io::Result<()> {
        self.0.mark(limit);
        Ok(())
    }
    fn reset_input(&mut self) -> io::Result<()> {
        self.0.reset();
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct BAMCodecV1_0;
impl BAMCodecV1_0 {
    pub const VERSION_1: HtsVersion = BAMCodec::BAM_DEFAULT_VERSION;
    pub const fn new() -> Self {
        Self
    }
    pub fn getDecoder(
        &self,
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<BAMDecoderV1_0, Error> {
        BAMDecoderV1_0::new(bundle, options)
    }
    pub fn getEncoder(
        &self,
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
    ) -> Result<BAMEncoderV1_0, Error> {
        BAMEncoderV1_0::new(bundle, options)
    }
}
impl Upgradeable for BAMCodecV1_0 {
    fn runVersionUpgrade(&mut self, _source: &HtsVersion, _target: &HtsVersion) -> bool {
        false
    }
}
impl HtsCodec<ReadsDecoderOptions, ReadsEncoderOptions> for BAMCodecV1_0 {
    type Decoder = dyn ReadsDecoder;
    type Encoder = dyn ReadsEncoder;
    fn getContentType(&self) -> HtsContentType {
        self.readsContentType()
    }
    fn getVersion(&self) -> HtsVersion {
        Self::VERSION_1
    }
    fn getFileFormat(&self) -> &str {
        BAMCodec.getFileFormat()
    }
    fn className(&self) -> &'static str {
        "htsjdk.beta.codecs.reads.bam.bamV1_0.BAMCodecV1_0"
    }
    fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        BAMCodec.canDecodeURI(path)
    }
    fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
    ) -> Result<bool, Error> {
        SamStreams::isBAMFile(&mut Probe(stream)).map_err(|e| {
            if let Some(inner) = e.get_ref() {
                if let Some(err) = inner.downcast_ref::<SAMFormatException>() {
                    return Error::new(err.getClassName(), err.getMessage().unwrap_or_default());
                }
                if let Some(err) = inner.downcast_ref::<RuntimeIOException>() {
                    return Error::new(err.getClassName(), err.getMessage().unwrap_or_default());
                }
            }
            Error::io(
                format!("Failure reading signature from stream for {source}"),
                e,
            )
        })
    }
    fn getSignatureLength(&self) -> i32 {
        Constants::DEFAULT_UNCOMPRESSED_BLOCK_SIZE as i32
    }
    fn getSignatureProbeLength(&self) -> i32 {
        Constants::MAX_COMPRESSED_BLOCK_SIZE as i32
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
        Err(ReadsCodecUtils::unsupported("Upgrade not yet implemented"))
    }
}
