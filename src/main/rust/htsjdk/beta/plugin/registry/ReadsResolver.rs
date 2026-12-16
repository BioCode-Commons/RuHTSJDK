//! Typed reads plugin lookup and construction.
#![allow(non_snake_case)]

use super::{
    super::{
        reads::{
            ReadsBundle, ReadsCodec, ReadsDecoder, ReadsDecoderOptions, ReadsEncoder,
            ReadsEncoderOptions,
        },
        HtsVersion,
    },
    HtsCodecResolver,
};
use crate::htsjdk::{
    beta::io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Type},
    io::IOPath,
};

use std::ops::Deref;

type Resolver = HtsCodecResolver<dyn ReadsCodec, ReadsDecoderOptions, ReadsEncoderOptions>;
type Result<T> = std::result::Result<T, Error>;

pub struct ReadsResolver(Resolver);

impl Default for ReadsResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for ReadsResolver {
    type Target = Resolver;
    fn deref(&self) -> &Resolver {
        &self.0
    }
}

impl ReadsResolver {
    pub fn new() -> Self {
        Self(Resolver::new(Type::CT_ALIGNED_READS))
    }

    pub fn getReadsDecoder(
        &self,
        path: impl IOPath + Send + Sync + 'static,
    ) -> Result<Box<dyn ReadsDecoder>> {
        self.getReadsDecoderWithOptions(path, &ReadsDecoderOptions::new())
    }
    /// Path-based read resolution automatically includes an existing companion index.
    pub fn getReadsDecoderWithOptions(
        &self,
        path: impl IOPath + Send + Sync + 'static,
        options: &ReadsDecoderOptions,
    ) -> Result<Box<dyn ReadsDecoder>> {
        let bundle = ReadsBundle::resolveIndex(path)?;
        self.getReadsDecoderFromBundleWithOptions(&bundle, options)
    }

    pub fn getReadsDecoderFromBundle(&self, bundle: &Bundle) -> Result<Box<dyn ReadsDecoder>> {
        self.getReadsDecoderFromBundleWithOptions(bundle, &ReadsDecoderOptions::new())
    }
    pub fn getReadsDecoderFromBundleWithOptions(
        &self,
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<Box<dyn ReadsDecoder>> {
        self.resolveForDecoding(bundle)?.getDecoder(bundle, options)
    }

    pub fn getReadsEncoder(
        &self,
        path: impl IOPath + Send + Sync + 'static,
    ) -> Result<Box<dyn ReadsEncoder>> {
        self.getReadsEncoderWithOptions(path, &ReadsEncoderOptions::new()?)
    }
    pub fn getReadsEncoderWithOptions(
        &self,
        path: impl IOPath + Send + Sync + 'static,
        options: &ReadsEncoderOptions,
    ) -> Result<Box<dyn ReadsEncoder>> {
        let bundle = ReadsBundle::new(path)?;
        self.getReadsEncoderFromBundle(&bundle, options)
    }
    /// By default select the newest matching version.
    pub fn getReadsEncoderFromBundle(
        &self,
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
    ) -> Result<Box<dyn ReadsEncoder>> {
        self.resolveForEncoding(bundle)?.getEncoder(bundle, options)
    }

    /// Explicit format and version bypass content-type and extension probing.
    pub fn getReadsEncoderForFormat(
        &self,
        bundle: &Bundle,
        options: &ReadsEncoderOptions,
        format: &str,
        version: &HtsVersion,
    ) -> Result<Box<dyn ReadsEncoder>> {
        self.resolveFormatAndVersion(format, version)?
            .getEncoder(bundle, options)
    }
}
