//! VCF 4.3 plugin registration and signature matching.
super::super::vcf_codec::version_codec!(
    VCFCodecV4_3,
    VCF_V43_VERSION,
    4,
    3,
    "##fileformat=VCFv4.3",
    VCFDecoderV4_3
);
