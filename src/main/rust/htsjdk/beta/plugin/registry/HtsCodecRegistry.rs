//! A typed registry of HTSJDK codec families. Private registries have separate
//! resolver tables and share the codec objects present at creation time.
#![allow(non_snake_case)]

use super::{
    super::{
        hapref::HaploidReferenceCodec, reads::ReadsCodec, variants::VariantsCodec, HtsContentType,
    },
    HaploidReferenceResolver, HtsDefaultRegistry, ReadsResolver, VariantsResolver,
};
use crate::htsjdk::beta::io::bundle::BundleResourceError;
use std::sync::Arc;

/// The family tag replaces the unchecked casts of a heterogeneous JVM codec.
/// Feature plugins are explicitly unsupported by the upstream registry.
#[derive(Clone)]
pub enum RegisteredCodec {
    HaploidReference(Arc<dyn HaploidReferenceCodec>),
    Reads(Arc<dyn ReadsCodec>),
    Variants(Arc<dyn VariantsCodec>),
    Features,
}

impl RegisteredCodec {
    pub(crate) fn getContentType(&self) -> HtsContentType {
        match self {
            Self::HaploidReference(codec) => codec.getContentType(),
            Self::Reads(codec) => codec.getContentType(),
            Self::Variants(codec) => codec.getContentType(),
            Self::Features => HtsContentType::FEATURES,
        }
    }
}

#[derive(Default)]
pub struct HtsCodecRegistry {
    reference: HaploidReferenceResolver,
    reads: ReadsResolver,
    variants: VariantsResolver,
}
impl HtsCodecRegistry {
    /// An empty registry. Use createPrivateRegistry to load all built-in codecs.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn registerCodec(
        &self,
        codec: RegisteredCodec,
    ) -> Result<Option<RegisteredCodec>, BundleResourceError> {
        use HtsContentType::*;
        use RegisteredCodec::*;
        match (codec.getContentType(), codec) {
            (HAPLOID_REFERENCE, HaploidReference(c)) => {
                Ok(self.reference.registerCodec(c).map(HaploidReference))
            }
            (ALIGNED_READS, Reads(c)) => Ok(self.reads.registerCodec(c).map(Reads)),
            (VARIANT_CONTEXTS, Variants(c)) => Ok(self.variants.registerCodec(c).map(Variants)),
            (FEATURES, _) => Err(BundleResourceError::new(
                "htsjdk.beta.exception.HtsjdkUnsupportedOperationException",
                "Features codec type not yet implemented",
            )),
            (declared, _) => Err(BundleResourceError::new(
                "java.lang.ClassCastException",
                format!("Codec does not implement the requested codec interface for {declared}"),
            )),
        }
    }

    pub fn createPrivateRegistry() -> Self {
        let registry = Self::new();
        for codec in HtsDefaultRegistry::getHaploidReferenceResolver().getCodecs() {
            registry.reference.registerCodec(codec);
        }
        for codec in HtsDefaultRegistry::getReadsResolver().getCodecs() {
            registry.reads.registerCodec(codec);
        }
        for codec in HtsDefaultRegistry::getVariantsResolver().getCodecs() {
            registry.variants.registerCodec(codec);
        }
        registry
    }
    pub fn getHaploidReferenceResolver(&self) -> &HaploidReferenceResolver {
        &self.reference
    }
    pub fn getReadsResolver(&self) -> &ReadsResolver {
        &self.reads
    }
    pub fn getVariantsResolver(&self) -> &VariantsResolver {
        &self.variants
    }
}
