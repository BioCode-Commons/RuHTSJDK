//! Typed variants plugin lookup and construction.
#![allow(non_snake_case)]

use super::{
    super::{
        variants::{
            VariantsBundle, VariantsCodec, VariantsDecoder, VariantsDecoderOptions,
            VariantsEncoder, VariantsEncoderOptions,
        },
        HtsVersion,
    },
    HtsCodecResolver,
};
use crate::htsjdk::beta::codecs::variants::vcf::vcfv4_2::VCFCodecV4_2;
use crate::htsjdk::{
    beta::io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Type},
    io::IOPath,
};
use std::ops::Deref;

type Resolver = HtsCodecResolver<dyn VariantsCodec, VariantsDecoderOptions, VariantsEncoderOptions>;
type Result<T> = std::result::Result<T, Error>;

pub struct VariantsResolver(Resolver);

impl Default for VariantsResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for VariantsResolver {
    type Target = Resolver;
    fn deref(&self) -> &Resolver {
        &self.0
    }
}

impl VariantsResolver {
    pub fn new() -> Self {
        Self(Resolver::new(Type::CT_VARIANT_CONTEXTS))
    }

    pub fn getVariantsDecoder(
        &self,
        path: impl IOPath + Send + Sync + 'static,
    ) -> Result<Box<dyn VariantsDecoder>> {
        self.getVariantsDecoderWithOptions(path, &VariantsDecoderOptions::new())
    }
    /// Only the primary variant resource is added. Supply a bundle for an explicit index.
    pub fn getVariantsDecoderWithOptions(
        &self,
        path: impl IOPath + Send + Sync + 'static,
        options: &VariantsDecoderOptions,
    ) -> Result<Box<dyn VariantsDecoder>> {
        let bundle = VariantsBundle::new(path)?;
        self.getVariantsDecoderFromBundleWithOptions(&bundle, options)
    }

    pub fn getVariantsDecoderFromBundle(
        &self,
        bundle: &Bundle,
    ) -> Result<Box<dyn VariantsDecoder>> {
        self.getVariantsDecoderFromBundleWithOptions(bundle, &VariantsDecoderOptions::new())
    }
    pub fn getVariantsDecoderFromBundleWithOptions(
        &self,
        bundle: &Bundle,
        options: &VariantsDecoderOptions,
    ) -> Result<Box<dyn VariantsDecoder>> {
        self.resolveForDecoding(bundle)?.getDecoder(bundle, options)
    }

    pub fn getVariantsEncoder(
        &self,
        path: impl IOPath + Send + Sync + 'static,
    ) -> Result<Box<dyn VariantsEncoder>> {
        self.getVariantsEncoderWithOptions(path, &VariantsEncoderOptions::new())
    }
    pub fn getVariantsEncoderWithOptions(
        &self,
        path: impl IOPath + Send + Sync + 'static,
        options: &VariantsEncoderOptions,
    ) -> Result<Box<dyn VariantsEncoder>> {
        let bundle = VariantsBundle::new(path)?;
        self.getVariantsEncoderFromBundle(&bundle, options)
    }
    /// HTSJDK requests VCF 4.2 explicitly even if a newer codec is registered.
    pub fn getVariantsEncoderFromBundle(
        &self,
        bundle: &Bundle,
        options: &VariantsEncoderOptions,
    ) -> Result<Box<dyn VariantsEncoder>> {
        self.resolveForEncodingVersion(bundle, &VCFCodecV4_2::VCF_V42_VERSION)?
            .getEncoder(bundle, options)
    }

    /// Explicit format and version bypass content-type and extension probing.
    pub fn getVariantsEncoderForFormat(
        &self,
        bundle: &Bundle,
        options: &VariantsEncoderOptions,
        format: &str,
        version: &HtsVersion,
    ) -> Result<Box<dyn VariantsEncoder>> {
        self.resolveFormatAndVersion(format, version)?
            .getEncoder(bundle, options)
    }
}
