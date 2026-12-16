//! Format recognition and typed decoder and encoder construction.
//! Codec families bind their associated types to the corresponding interfaces.
#![allow(non_snake_case)]

use super::{HtsContentType, HtsDecoderOptions, HtsEncoderOptions, HtsVersion, Upgradeable};
use crate::htsjdk::{
    beta::io::bundle::{Bundle, BundleResourceError, SignatureStream},
    io::IOPath,
};

pub trait HtsCodec<D: HtsDecoderOptions, E: HtsEncoderOptions>: Upgradeable + Send + Sync {
    type Decoder: ?Sized;
    type Encoder: ?Sized;

    fn getContentType(&self) -> HtsContentType;
    fn getVersion(&self) -> HtsVersion;
    fn getFileFormat(&self) -> &str;
    fn className(&self) -> &'static str;
    fn getDisplayName(&self) -> String {
        format!(
            "{}/{}/{}",
            self.getFileFormat(),
            self.getVersion(),
            self.className()
        )
    }
    fn ownsURI(&self, _path: &dyn IOPath) -> bool {
        false
    }
    fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, BundleResourceError>;
    fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
    ) -> Result<bool, BundleResourceError>;
    fn getSignatureLength(&self) -> i32;
    fn getSignatureProbeLength(&self) -> i32 {
        self.getSignatureLength()
    }
    fn getDecoder(
        &self,
        bundle: &Bundle,
        options: &D,
    ) -> Result<Box<Self::Decoder>, BundleResourceError>;
    fn getEncoder(
        &self,
        bundle: &Bundle,
        options: &E,
    ) -> Result<Box<Self::Encoder>, BundleResourceError>;

    /// Use this overload to distinguish a failed upgrade from an unsupported operation.
    fn tryRunVersionUpgrade(
        &mut self,
        source: &HtsVersion,
        target: &HtsVersion,
    ) -> Result<bool, BundleResourceError> {
        Ok(self.runVersionUpgrade(source, target))
    }
}
