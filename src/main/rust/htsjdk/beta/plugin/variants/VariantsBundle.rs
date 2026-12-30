//! Variant data with an optional index. HTSJDK iterates an unordered set of
//! index suffixes. The native default checks .idx then .tbi when both exist.
//! Call resolveIndexWithOrder to supply a specific discovery order.
#![allow(non_snake_case)]
use crate::htsjdk::{
    beta::io::{
        bundle::{
            Bundle, BundleJSON, BundleResource, BundleResourceError as Error,
            BundleResourceType as Type, IOPathResource,
        },
        IOPathUtils,
    },
    io::{HtsPath, IOPath},
    samtools::util::{FileExtensions as Ext, Log},
};
use std::{fmt, ops::Deref, sync::Arc};
type Resource = Arc<dyn BundleResource>;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VariantsBundle(Bundle);
impl VariantsBundle {
    pub fn new(variants: impl IOPath + Send + Sync + 'static) -> Result<Self> {
        Self::fromResources([Self::toInputResource(Type::CT_VARIANT_CONTEXTS, variants)?])
    }
    pub fn withIndex(
        variants: impl IOPath + Send + Sync + 'static,
        index: impl IOPath + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::fromResources([
            Self::toInputResource(Type::CT_VARIANT_CONTEXTS, variants)?,
            Self::toInputResource(Type::CT_VARIANTS_INDEX, index)?,
        ])
    }
    pub fn fromResources(resources: impl IntoIterator<Item = Resource>) -> Result<Self> {
        Bundle::new(Type::CT_VARIANT_CONTEXTS, resources).map(Self)
    }
    pub fn getVariants(&self) -> &Resource {
        self.0.getPrimaryResource()
    }
    pub fn getIndex(&self) -> Option<&Resource> {
        self.0.get(Type::CT_VARIANTS_INDEX)
    }
    pub fn getVariantsBundleFromPath(path: &dyn IOPath) -> Result<Self> {
        Self::getVariantsBundleFromString(&IOPathUtils::getStringFromPath(path)?)
    }
    pub fn getVariantsBundleFromPathWith<T: IOPath + Send + Sync + 'static>(
        path: &dyn IOPath,
        make: impl Fn(&str) -> Result<T>,
    ) -> Result<Self> {
        Self::getVariantsBundleFromStringWith(&IOPathUtils::getStringFromPath(path)?, make)
    }
    pub fn getVariantsBundleFromString(raw: &str) -> Result<Self> {
        Self::getVariantsBundleFromStringWith(raw, |uri| Ok(HtsPath::new(uri)?))
    }
    pub fn getVariantsBundleFromStringWith<T: IOPath + Send + Sync + 'static>(
        raw: &str,
        make: impl Fn(&str) -> Result<T>,
    ) -> Result<Self> {
        Self::fromResources(
            BundleJSON::toBundleWith(raw, make)?
                .getResources()
                .iter()
                .cloned(),
        )
    }
    pub fn resolveIndex(path: &dyn IOPath) -> Result<Option<HtsPath>> {
        Self::resolveIndexWith(path, |raw| Ok(HtsPath::new(raw)?))
    }
    pub fn resolveIndexWith<T: IOPath>(
        path: &dyn IOPath,
        make: impl Fn(&str) -> Result<T>,
    ) -> Result<Option<T>> {
        Self::resolveIndexWithOrder(path, make, [Ext::TRIBBLE_INDEX, Ext::TABIX_INDEX])
    }
    pub fn resolveIndexWithOrder<'a, T: IOPath>(
        path: &dyn IOPath,
        make: impl Fn(&str) -> Result<T>,
        extensions: impl IntoIterator<Item = &'a str>,
    ) -> Result<Option<T>> {
        for ext in extensions {
            let candidate = IOPathUtils::appendExtensionWith(path, ext, &make)?;
            if candidate.toPath()?.exists() {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }
    fn toInputResource(kind: &str, path: impl IOPath + Send + Sync + 'static) -> Result<Resource> {
        // Inference runs for the primary path too. It is advisory only.
        if let Some((inferred, _)) = Self::getInferredContentTypes(&path) {
            if kind != inferred {
                Log::getInstance("VariantsBundle").warn([format!(
                    "Provided content type \"{kind}\" for \"{}\" doesn't match derived content type \"{inferred}\"",
                    path.getRawInputString()
                )]);
            }
        }
        Ok(Arc::new(IOPathResource::new(path, kind, None)?))
    }
    fn getInferredContentTypes(path: &dyn IOPath) -> Option<(&'static str, &'static str)> {
        let format = match path.getExtension()? {
            Ext::VCF | Ext::COMPRESSED_VCF | Ext::COMPRESSED_VCF_BGZ => Type::FMT_VARIANTS_VCF,
            _ => return None,
        };
        Some((Type::CT_VARIANT_CONTEXTS, format))
    }
    pub fn intoBundle(self) -> Bundle {
        self.0
    }
}
impl AsRef<Bundle> for VariantsBundle {
    fn as_ref(&self) -> &Bundle {
        &self.0
    }
}
impl Deref for VariantsBundle {
    type Target = Bundle;
    fn deref(&self) -> &Bundle {
        &self.0
    }
}
impl fmt::Display for VariantsBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}
