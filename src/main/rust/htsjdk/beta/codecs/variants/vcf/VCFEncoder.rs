//! Variant bundle output and header requirements for the VCF plugins.
#![allow(non_snake_case)]
use super::VariantsCodecUtils as Utils;
use crate::htsjdk::{
    beta::{
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Resource},
        plugin::{
            variants::{VariantsEncoder, VariantsEncoderOptions, VariantsFormats},
            HtsEncoder, HtsVersion,
        },
    },
    io::IOPath,
    variant::{
        variantcontext::{
            writer::{
                Options, OutputType, VariantContextWriter, VariantContextWriterBuilder as Builder,
            },
            VariantContext,
        },
        vcf::VCFHeader,
    },
};
use std::sync::Arc;

pub struct VCFEncoder<const MAJOR: i32, const MINOR: i32> {
    bundle: Bundle,
    options: VariantsEncoderOptions,
    display: String,
    writer: Option<Box<dyn VariantContextWriter>>,
}
impl<const MAJOR: i32, const MINOR: i32> VCFEncoder<MAJOR, MINOR> {
    pub fn new(bundle: &Bundle, options: &VariantsEncoderOptions) -> Result<Self, Error> {
        let display = bundle
            .getOrThrow(Resource::CT_VARIANT_CONTEXTS)?
            .getDisplayName()
            .to_owned();
        Ok(Self {
            bundle: bundle.clone(),
            options: options.shared(),
            display,
            writer: None,
        })
    }
    pub fn getOutputBundle(&self) -> &Bundle {
        &self.bundle
    }
    pub fn getVariantsEncoderOptions(&self) -> &VariantsEncoderOptions {
        &self.options
    }
    /// Mutable view of the same options returned by getVariantsEncoderOptions.
    pub fn getVariantsEncoderOptionsMut(&mut self) -> &mut VariantsEncoderOptions {
        &mut self.options
    }
    fn getVCFWriter(&self) -> Result<Box<dyn VariantContextWriter>, Error> {
        let mut builder = self.variantsEncoderOptionsToVariantContextWriterBuilder();
        self.setWriterBuilderOutputs(&mut builder)?;
        builder
            .build()
            .map_err(|e| Utils::convert(e, format!("Exception opening output {}", self.display)))
    }
    fn variantsEncoderOptionsToVariantContextWriterBuilder(&self) -> Builder {
        let mut builder = Builder::new();
        // The reference plugin retains the async setting in the options but
        // does not transfer it to VariantContextWriterBuilder.
        builder
            .clearOptions()
            .setBuffer(self.options.getBufferSize())
            .modifyOption(
                Options::INDEX_ON_THE_FLY,
                Utils::bundleContainsIndex(&self.bundle),
            )
            .modifyOption(
                Options::ALLOW_MISSING_FIELDS_IN_HEADER,
                self.options.isAllowFieldsMissingFromHeader(),
            )
            .modifyOption(
                Options::DO_NOT_WRITE_GENOTYPES,
                self.options.isWriteSitesOnly(),
            )
            .modifyOption(
                Options::WRITE_FULL_FORMAT_FIELD,
                self.options.isWriteFullFormatField(),
            );
        builder
    }
    fn setWriterBuilderOutputs(&self, builder: &mut Builder) -> Result<(), Error> {
        let resource = self.bundle.getOrThrow(Resource::CT_VARIANT_CONTEXTS)?;
        if !resource.hasOutputType() {
            return Err(Utils::argument(format!(
                "The provided {} resource ({resource}) must be a writeable/output resource",
                Resource::CT_VARIANT_CONTEXTS
            )));
        }
        let index = self.getIndexIOPath()?;
        // Repeat resource access in the same order as the plugin. A custom
        // resource can observe each request or return a different handle.
        if resource.getIOPath().is_some() {
            let path = resource.getIOPath().ok_or_else(Self::empty_resource)?;
            builder.setOutputPath(path.toPath()?).map_err(|e| {
                Utils::convert(e, format!("Exception opening output {}", self.display))
            })?;
            self.validateImputedOutputType(path)?;
        } else if resource.getOutputStream()?.is_some() {
            if let Some(index) = index {
                return Err(Utils::unsupported(format!(
                    "Can't write a VCF index to file {} when output is written to a stream {resource}",index.getRawInputString()
                )));
            }
            let output = resource
                .getOutputStream()?
                .ok_or_else(Self::empty_resource)?;
            builder.setOutputVCFStream(output);
        }
        Ok(())
    }
    fn empty_resource() -> Error {
        Error::new("java.util.NoSuchElementException", "No value present")
    }
    fn validateImputedOutputType(&self, path: &dyn IOPath) -> Result<(), Error> {
        let derived = Builder::determineOutputTypeFromFile(path.toPath()?)
            .map_err(|e| Utils::convert(e, format!("Exception opening output {}", self.display)))?;
        if !matches!(derived, OutputType::VCF | OutputType::BLOCK_COMPRESSED_VCF) {
            return Err(Error::new(
                "htsjdk.beta.exception.HtsjdkPluginException",
                format!(
                    "An unsupported output type {derived} was derived for the resource {} ",
                    path.getRawInputString()
                ),
            ));
        }
        Ok(())
    }
    fn getIndexIOPath(&self) -> Result<Option<&dyn IOPath>, Error> {
        let Some(index) = self.bundle.get(Resource::CT_VARIANTS_INDEX) else {
            return Ok(None);
        };
        if !index.hasOutputType() {
            return Err(Utils::argument(format!(
                "The provided {} index resource ({index}) must be a writeable/output resource",
                Resource::CT_VARIANTS_INDEX
            )));
        }
        if index.getIOPath().is_none() {
            return Err(Utils::unsupported(
                "Writing a VCF index to a stream not implemented",
            ));
        }
        Ok(index.getIOPath())
    }
}
impl<const MAJOR: i32, const MINOR: i32> VariantsEncoder for VCFEncoder<MAJOR, MINOR> {}
impl<const MAJOR: i32, const MINOR: i32> HtsEncoder<VCFHeader, VariantContext>
    for VCFEncoder<MAJOR, MINOR>
{
    fn getFileFormat(&self) -> &str {
        VariantsFormats::VCF
    }
    fn getVersion(&self) -> HtsVersion {
        HtsVersion::new(MAJOR, MINOR, 0)
    }
    fn getDisplayName(&self) -> &str {
        &self.display
    }
    fn setHeader(&mut self, header: Arc<VCFHeader>) -> Result<(), Error> {
        self.writer = Some(self.getVCFWriter()?);
        self.writer
            .as_mut()
            .expect("writer installed")
            .writeHeader(&header)
            .map_err(|e| Utils::convert(e, format!("Exception writing header to {}", self.display)))
    }
    fn write(&mut self, record: VariantContext) -> Result<(), Error> {
        let writer = self.writer.as_mut().ok_or_else(|| {
            Error::new(
                "java.lang.IllegalStateException",
                "The VCF encoder must have a valid header before records can be written",
            )
        })?;
        writer
            .add(record)
            .map_err(|e| Utils::convert(e, format!("Exception writing to {}", self.display)))
    }
    fn close(&mut self) -> Result<(), Error> {
        if let Some(writer) = &mut self.writer {
            writer
                .close()
                .map_err(|e| Utils::convert(e, format!("Exception closing {}", self.display)))?;
        }
        Ok(())
    }
}
