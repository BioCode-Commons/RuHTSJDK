//! VCF 4.1 plugin registration and signature matching.
super::super::vcf_codec::version_codec!(
    VCFCodecV4_1,
    VCF_V41_VERSION,
    4,
    1,
    "##fileformat=VCFv4.1",
    VCFDecoderV4_1,
    VCFEncoderV4_1
);
