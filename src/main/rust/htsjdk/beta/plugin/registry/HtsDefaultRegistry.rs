//! Default registry for the thirteen codecs listed by HTSJDK 5.0.0.
//! The native provider list replaces JVM ServiceLoader discovery. Additional
//! codecs can be registered explicitly on the appropriate resolver.
#![allow(non_snake_case)]

use super::{HaploidReferenceResolver, HtsCodecRegistry, ReadsResolver, VariantsResolver};
use crate::htsjdk::beta::codecs::{
    hapref::fasta::FASTACodecV1_0,
    reads::{
        bam::bamV1_0::BAMCodecV1_0,
        cram::{cramV2_1::CRAMCodecV2_1, cramV3_0::CRAMCodecV3_0, cramV3_1::CRAMCodecV3_1},
        htsget::htsgetBAMV1_2::HtsgetBAMCodecV1_2,
        sam::samV1_0::SAMCodecV1_0,
    },
    variants::vcf::{
        vcfv3_2::VCFCodecV3_2, vcfv3_3::VCFCodecV3_3, vcfv4_0::VCFCodecV4_0, vcfv4_1::VCFCodecV4_1,
        vcfv4_2::VCFCodecV4_2, vcfv4_3::VCFCodecV4_3,
    },
};
use std::sync::{Arc, OnceLock};

pub struct HtsDefaultRegistry;

impl HtsDefaultRegistry {
    fn registry() -> &'static HtsCodecRegistry {
        static INSTANCE: OnceLock<HtsCodecRegistry> = OnceLock::new();
        INSTANCE.get_or_init(|| {
            let registry = HtsCodecRegistry::new();
            registry
                .getHaploidReferenceResolver()
                .registerCodec(Arc::new(FASTACodecV1_0::new()));
            let reads = registry.getReadsResolver();
            reads.registerCodec(Arc::new(SAMCodecV1_0::new()));
            reads.registerCodec(Arc::new(BAMCodecV1_0::new()));
            reads.registerCodec(Arc::new(CRAMCodecV2_1::new()));
            reads.registerCodec(Arc::new(CRAMCodecV3_0::new()));
            reads.registerCodec(Arc::new(CRAMCodecV3_1::new()));
            reads.registerCodec(Arc::new(HtsgetBAMCodecV1_2::new()));
            let variants = registry.getVariantsResolver();
            variants.registerCodec(Arc::new(VCFCodecV3_2::new()));
            variants.registerCodec(Arc::new(VCFCodecV3_3::new()));
            variants.registerCodec(Arc::new(VCFCodecV4_0::new()));
            variants.registerCodec(Arc::new(VCFCodecV4_1::new()));
            variants.registerCodec(Arc::new(VCFCodecV4_2::new()));
            variants.registerCodec(Arc::new(VCFCodecV4_3::new()));
            registry
        })
    }

    pub fn getHaploidReferenceResolver() -> &'static HaploidReferenceResolver {
        Self::registry().getHaploidReferenceResolver()
    }
    pub fn getReadsResolver() -> &'static ReadsResolver {
        Self::registry().getReadsResolver()
    }
    pub fn getVariantsResolver() -> &'static VariantsResolver {
        Self::registry().getVariantsResolver()
    }
}
