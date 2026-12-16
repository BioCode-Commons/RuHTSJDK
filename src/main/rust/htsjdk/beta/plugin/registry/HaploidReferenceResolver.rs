//! Resolve concrete haploid reference decoders from paths and bundles.
#![allow(non_snake_case)]

use super::{
    super::hapref::{
        HaploidReferenceCodec, HaploidReferenceDecoder, HaploidReferenceDecoderOptions,
        HaploidReferenceEncoderOptions,
    },
    HtsCodecResolver,
};
use crate::htsjdk::{
    beta::io::bundle::{
        Bundle, BundleBuilder, BundleResourceError as Error, BundleResourceType as Type,
        IOPathResource,
    },
    io::{HtsPath, IOPath},
    samtools::{
        reference::ReferenceSequenceFileFactory as Factory,
        util::{FileExtensions, GZIIndex, IOUtil},
    },
};
use std::{ops::Deref, path::Path, sync::Arc};

type Resolver = HtsCodecResolver<
    dyn HaploidReferenceCodec,
    HaploidReferenceDecoderOptions,
    HaploidReferenceEncoderOptions,
>;
type Result<T> = std::result::Result<T, Error>;

pub struct HaploidReferenceResolver(Resolver);

impl Default for HaploidReferenceResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for HaploidReferenceResolver {
    type Target = Resolver;
    fn deref(&self) -> &Resolver {
        &self.0
    }
}

impl HaploidReferenceResolver {
    pub fn new() -> Self {
        Self(Resolver::new(Type::CT_HAPLOID_REFERENCE))
    }

    pub fn getHaploidReferenceDecoder(
        &self,
        path: impl IOPath + Send + Sync + 'static,
    ) -> Result<Box<dyn HaploidReferenceDecoder>> {
        self.getHaploidReferenceDecoderWithOptions(path, &HaploidReferenceDecoderOptions::new())
    }

    pub fn getHaploidReferenceDecoderWithOptions(
        &self,
        path: impl IOPath + Send + Sync + 'static,
        options: &HaploidReferenceDecoderOptions,
    ) -> Result<Box<dyn HaploidReferenceDecoder>> {
        let bundle = Self::referenceBundleFromFastaPath(path)?;
        self.getHaploidReferenceDecoderFromBundleWithOptions(&bundle, options)
    }

    pub fn getHaploidReferenceDecoderFromBundle(
        &self,
        bundle: &Bundle,
    ) -> Result<Box<dyn HaploidReferenceDecoder>> {
        self.getHaploidReferenceDecoderFromBundleWithOptions(
            bundle,
            &HaploidReferenceDecoderOptions::new(),
        )
    }

    pub fn getHaploidReferenceDecoderFromBundleWithOptions(
        &self,
        bundle: &Bundle,
        options: &HaploidReferenceDecoderOptions,
    ) -> Result<Box<dyn HaploidReferenceDecoder>> {
        self.resolveForDecoding(bundle)?.getDecoder(bundle, options)
    }

    pub fn referenceBundleFromFastaPath(
        path: impl IOPath + Send + Sync + 'static,
    ) -> Result<Bundle> {
        Self::referenceBundleFromSharedFastaPath(Arc::new(path))
    }

    pub fn referenceBundleFromFastaPathWith<T: IOPath + Send + Sync + 'static>(
        path: impl IOPath + Send + Sync + 'static,
        make: impl FnMut(&str) -> Result<T>,
    ) -> Result<Bundle> {
        Self::referenceBundleFromSharedFastaPathWith(Arc::new(path), make)
    }

    /// Retain the caller's existing path object, including its provider and
    /// stream configuration, when constructing the primary bundle resource.
    pub fn referenceBundleFromSharedFastaPath(
        path: Arc<dyn IOPath + Send + Sync>,
    ) -> Result<Bundle> {
        let source = Arc::clone(&path);
        Self::referenceBundleFromSharedFastaPathWith(path, |uri| Ok(source.providerSibling(uri)?))
    }

    pub fn referenceBundleFromSharedFastaPathWith<T: IOPath + Send + Sync + 'static>(
        path: Arc<dyn IOPath + Send + Sync>,
        mut make: impl FnMut(&str) -> Result<T>,
    ) -> Result<Bundle> {
        if !path.getScheme().eq_ignore_ascii_case("file") {
            return Self::provider_bundle(path, make);
        }
        let mut builder = BundleBuilder::new();
        let local = path.toPath()?.to_owned();
        builder.addPrimary(Arc::new(IOPathResource::fromShared(
            path,
            Type::CT_HAPLOID_REFERENCE,
            None,
        )?))?;
        let mut secondary = |file: &Path, kind: &str| -> Result<()> {
            let uri = HtsPath::new(&file.to_string_lossy())?;
            builder.addSecondary(Arc::new(IOPathResource::new(
                make(uri.getURIString())?,
                kind,
                None,
            )?));
            Ok(())
        };
        let dict = Factory::getDefaultDictionaryForReferenceSequence(&local)
            .map_err(|e| Error::new("java.lang.IllegalArgumentException", e.to_string()))?;
        if dict.exists() {
            secondary(&dict, Type::CT_REFERENCE_DICTIONARY)?;
        }
        let index = Factory::getFastaIndexFileName(&local);
        if index.exists() {
            secondary(&index, Type::CT_REFERENCE_INDEX)?;
        }
        if IOUtil::isBlockCompressedWithExtension(&local, true).map_err(|_| {
            Error::new(
                "htsjdk.beta.exception.HtsjdkException",
                "Error while checking for block compression",
            )
        })? {
            // Unlike the FAI and dictionary, the GZI is added even if it is missing.
            secondary(
                &GZIIndex::resolveIndexNameForBgzipFile(local),
                Type::CT_REFERENCE_INDEX_GZI,
            )?;
        }
        builder.build()
    }

    fn provider_bundle<T: IOPath + Send + Sync + 'static>(
        path: Arc<dyn IOPath + Send + Sync>,
        mut make: impl FnMut(&str) -> Result<T>,
    ) -> Result<Bundle> {
        let location = path.toPath()?.to_string_lossy();
        let base = location.split(['?', '#']).next().unwrap_or_default();
        let extension = Factory::FASTA_EXTENSIONS
            .iter()
            .copied()
            .find(|extension| base.ends_with(extension))
            .ok_or_else(|| {
                Error::new(
                    "java.lang.IllegalArgumentException",
                    format!("File is not a supported reference file type: {location}"),
                )
            })?;
        let mut builder = BundleBuilder::new();
        builder.addPrimary(Arc::new(IOPathResource::fromShared(
            Arc::clone(&path),
            Type::CT_HAPLOID_REFERENCE,
            None,
        )?))?;
        let dictionary = format!(
            "{}{}",
            &base[..base.len() - extension.len()],
            FileExtensions::DICT
        );
        let index = format!("{base}{}", FileExtensions::FASTA_INDEX);
        for (uri, kind) in [
            (dictionary, Type::CT_REFERENCE_DICTIONARY),
            (index, Type::CT_REFERENCE_INDEX),
        ] {
            if Factory::exists(&path.providerSibling(&uri)?)? {
                builder.addSecondary(Arc::new(IOPathResource::new(make(&uri)?, kind, None)?));
            }
        }
        if Factory::provider_block_compressed(path.as_ref()).map_err(|_| {
            Error::new(
                "htsjdk.beta.exception.HtsjdkException",
                "Error while checking for block compression",
            )
        })? {
            let uri = format!("{base}{}", FileExtensions::GZI);
            builder.addSecondary(Arc::new(IOPathResource::new(
                make(&uri)?,
                Type::CT_REFERENCE_INDEX_GZI,
                None,
            )?));
        }
        builder.build()
    }
}
