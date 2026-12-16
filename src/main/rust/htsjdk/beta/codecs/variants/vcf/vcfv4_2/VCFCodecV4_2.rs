//! VCF 4.2 plugin registration and signature matching.
super::super::vcf_codec::version_codec!(
    VCFCodecV4_2,
    VCF_V42_VERSION,
    4,
    2,
    "##fileformat=VCFv4.2",
    VCFDecoderV4_2,
    VCFEncoderV4_2
);
