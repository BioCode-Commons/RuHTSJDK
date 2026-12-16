//! Variant decoders expose a VCF header and yield VariantContext records.
#![allow(non_snake_case)]
use super::super::HtsDecoder;
use crate::htsjdk::{
    beta::io::bundle::BundleResourceError,
    variant::{variantcontext::VariantContext, vcf::VCFHeader},
};
pub trait VariantsDecoder: HtsDecoder<VCFHeader, VariantContext> {
    /// These two fallible counterparts preserve the VCF plugin's missing
    /// index diagnostics, which the boolean HtsQuery methods cannot carry.
    fn tryIsQueryable(&self) -> Result<bool, BundleResourceError> {
        Ok(self.isQueryable())
    }
    fn tryHasIndex(&self) -> Result<bool, BundleResourceError> {
        Ok(self.hasIndex())
    }
}
