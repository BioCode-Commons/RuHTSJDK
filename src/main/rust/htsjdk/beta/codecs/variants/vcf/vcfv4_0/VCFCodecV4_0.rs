//! VCF 4.0 plugin registration and signature matching.
super::super::vcf_codec::version_codec!(
    VCFCodecV4_0,
    VCF_V40_VERSION,
    4,
    0,
    "##fileformat=VCFv4.0",
    VCFDecoderV4_0,
    VCFEncoderV4_0
);
