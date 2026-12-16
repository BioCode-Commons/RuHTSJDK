//! VCF 3.2 plugin registration and signature matching.
super::super::vcf_codec::version_codec!(
    VCFCodecV3_2,
    VCF_V32_VERSION,
    3,
    2,
    "##format=VCRv3.2",
    VCFDecoderV3_2,
    VCFEncoderV3_2
);
