//! CRAM encoder lifecycle. As in HTSJDK, all plugin versions delegate to
//! the default writer strategy. The plugin version is separate from the
//! version the writer selects for the serialized file.
#![allow(non_snake_case)]

use super::{CRAMCodec, CRAMEncoderOptions};
use crate::htsjdk::{
    beta::{
        codecs::reads::ReadsCodecUtils as Utils,
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Type},
        plugin::{
            reads::{ReadsEncoderOptions, ReadsFormats},
            HtsEncoder, HtsVersion,
        },
    },
    samtools::{
        cram::{
            r#ref::{CRAMReferenceSource, ReferenceSource},
            structure::CRAMEncodingStrategy,
        },
        CRAMFileWriter, SAMFileHeader, SAMFileWriter, SAMFileWriterFactory, SAMRecord,
    },
    utils::ValidationUtils,
};
use std::sync::Arc;

pub struct CRAMEncoder<const MAJOR: i32 = 3, const MINOR: i32 = 0> {
    bundle: Bundle,
    options: ReadsEncoderOptions,
    name: String,
    writer: Option<Box<dyn SAMFileWriter>>,
}
impl<const MAJOR: i32, const MINOR: i32> CRAMEncoder<MAJOR, MINOR> {
    pub fn new(bundle: &Bundle, options: &ReadsEncoderOptions) -> Result<Self, Error> {
        let name = bundle
            .getOrThrow(Type::CT_ALIGNED_READS)?
            .getDisplayName()
            .to_owned();
        Ok(Self {
            bundle: bundle.clone(),
            options: options.clone(),
            name,
            writer: None,
        })
    }
    pub fn getOutputBundle(&self) -> &Bundle {
        &self.bundle
    }
    pub fn getReadsEncoderOptions(&self) -> &ReadsEncoderOptions {
        &self.options
    }
    pub fn getCRAMReferenceSource(
        options: &CRAMEncoderOptions,
    ) -> Result<Box<dyn CRAMReferenceSource>, Error> {
        if let Some(source) = options.getReferenceSource() {
            Ok(Box::new(source))
        } else if let Some(path) = options.getReferencePath() {
            CRAMCodec::getCRAMReferenceSource(path)
        } else {
            Ok(ReferenceSource::getDefaultCRAMReferenceSource())
        }
    }
    fn getCRAMWriter(&self, header: Arc<SAMFileHeader>) -> Result<Box<dyn SAMFileWriter>, Error> {
        let reads = self.bundle.getOrThrow(Type::CT_ALIGNED_READS)?;
        let options = self.options.getCRAMEncoderOptions();
        if self.options.isPreSorted() {
            // This overload opens the stream before resolving the reference
            // and ignores the bundle's index and MD5 resources.
            let (output, name) = if let Some(path) = reads.getIOPath() {
                (path.getOutputStream()?, path.getRawInputString())
            } else {
                (
                    reads.getOutputStream()?.ok_or_else(|| {
                        Error::new("java.util.NoSuchElementException", "No value present")
                    })?,
                    reads.getDisplayName(),
                )
            };
            let source = Self::getCRAMReferenceSource(options)?;
            let writer = CRAMFileWriter::withOwnedEncodingStrategy(
                CRAMEncodingStrategy::new(),
                output,
                None,
                true,
                source,
                header,
                Some(name),
            )
            .map_err(Utils::writeError)?;
            return Ok(Box::new(writer));
        }
        let mut factory = SAMFileWriterFactory::new();
        if let Some(index) = self.bundle.get(Type::CT_READS_INDEX) {
            if index.getIOPath().is_none() {
                return Err(Utils::unsupported(
                    "Writing a CRAM index to a stream is not yet supported",
                ));
            }
            factory.setCreateIndex(true);
        }
        if self.bundle.get(Type::CT_MD5).is_some() {
            return Err(Utils::unsupported("Can't yet specify an MD5 resource name"));
        }
        let reference = options.getReferencePath().ok_or_else(|| {
            Error::new(
                "java.lang.IllegalArgumentException",
                "An IOPath reference is required to create a CRAM encoder",
            )
        })?;
        let output = reads.getIOPath().ok_or_else(|| {
            Error::new(
                "java.lang.IllegalArgumentException",
                format!(
                    "An reads IOPath resource is required to create a CRAM encoder ({})",
                    self.bundle
                ),
            )
        })?;
        let writer = factory
            .makeCRAMWriter(header, false, output.toPath()?, Some(reference.toPath()?))
            .map_err(Utils::writeError)?;
        Ok(Box::new(writer))
    }
    pub(crate) fn setHeaderNullable(
        &mut self,
        header: Option<Arc<SAMFileHeader>>,
    ) -> Result<(), Error> {
        let header = ValidationUtils::nonNullNamed(header, "samFileHeader")?;
        if self.writer.is_some() {
            return Err(Error::new(
                "java.lang.IllegalStateException",
                format!(
                    "A SAMFileHeader has already been has already been set for encoder {}",
                    self.name
                ),
            ));
        }
        self.writer = Some(self.getCRAMWriter(header)?);
        Ok(())
    }
    pub(crate) fn writeNullable(&mut self, record: Option<SAMRecord>) -> Result<(), Error> {
        let record = ValidationUtils::nonNullNamed(record, "record")?;
        let writer = self.writer.as_mut().ok_or_else(|| {
            Error::new(
                "java.lang.IllegalStateException",
                format!(
                    "A SAMFileHeader must be set to establish a CRAM writer for {}",
                    self.name
                ),
            )
        })?;
        writer.addAlignment(record).map_err(Utils::writeError)
    }
}
impl<const MAJOR: i32, const MINOR: i32> HtsEncoder<SAMFileHeader, SAMRecord>
    for CRAMEncoder<MAJOR, MINOR>
{
    fn getVersion(&self) -> HtsVersion {
        HtsVersion::new(MAJOR, MINOR, 0)
    }
    fn getFileFormat(&self) -> &str {
        ReadsFormats::CRAM
    }
    fn getDisplayName(&self) -> &str {
        &self.name
    }
    fn setHeader(&mut self, header: Arc<SAMFileHeader>) -> Result<(), Error> {
        self.setHeaderNullable(Some(header))
    }
    fn write(&mut self, record: SAMRecord) -> Result<(), Error> {
        self.writeNullable(Some(record))
    }
    fn close(&mut self) -> Result<(), Error> {
        if let Some(writer) = &mut self.writer {
            writer.close().map_err(Utils::writeError)?;
        }
        Ok(())
    }
}
