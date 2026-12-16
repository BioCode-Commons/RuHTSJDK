//! Standard resource content types and format identifiers.
use crate::htsjdk::beta::plugin::{reads::ReadsFormats, variants::VariantsFormats};

#[derive(Debug, Clone, Copy, Default)]
pub struct BundleResourceType;
impl BundleResourceType {
    pub const CT_ALIGNED_READS: &'static str = "ALIGNED_READS";
    pub const CT_VARIANT_CONTEXTS: &'static str = "VARIANT_CONTEXTS";
    pub const CT_HAPLOID_REFERENCE: &'static str = "HAPLOID_REFERENCE";
    pub const CT_FEATURES: &'static str = "FEATURES";
    pub const FMT_READS_SAM: &'static str = ReadsFormats::SAM;
    pub const FMT_READS_BAM: &'static str = ReadsFormats::BAM;
    pub const FMT_READS_CRAM: &'static str = ReadsFormats::CRAM;
    pub const FMT_READS_HTSGET_BAM: &'static str = ReadsFormats::HTSGET_BAM;
    pub const CT_READS_INDEX: &'static str = "READS_INDEX";
    pub const FMT_READS_INDEX_BAI: &'static str = "BAI";
    pub const FMT_READS_INDEX_CRAI: &'static str = "CRAI";
    pub const FMT_READS_INDEX_CSI: &'static str = "CSI";
    pub const FMT_VARIANTS_VCF: &'static str = VariantsFormats::VCF;
    pub const FMT_VARIANTS_BCF: &'static str = VariantsFormats::BCF;
    pub const CT_VARIANTS_INDEX: &'static str = "VARIANTS_INDEX";
    pub const CT_REFERENCE_DICTIONARY: &'static str = "REFERENCE_DICTIONARY";
    pub const CT_REFERENCE_INDEX: &'static str = "REFERENCE_INDEX";
    pub const CT_REFERENCE_INDEX_GZI: &'static str = "REFERENCE_INDEX_GZI";
    pub const CT_MD5: &'static str = "MD5";
}
