//! A variant encoder consumes records under a previously installed VCF header.
use super::super::HtsEncoder;
use crate::htsjdk::variant::{variantcontext::VariantContext, vcf::VCFHeader};
pub trait VariantsEncoder: HtsEncoder<VCFHeader, VariantContext> {}
