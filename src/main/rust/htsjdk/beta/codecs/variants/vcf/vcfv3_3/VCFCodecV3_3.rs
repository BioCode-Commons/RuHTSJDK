//! VCF 3.3 plugin registration and signature matching.
super::super::vcf_codec::version_codec!(
    VCFCodecV3_3,
    VCF_V33_VERSION,
    3,
    3,
    "##fileformat=VCFv3.3",
    VCFDecoderV3_3,
    VCFEncoderV3_3
);
