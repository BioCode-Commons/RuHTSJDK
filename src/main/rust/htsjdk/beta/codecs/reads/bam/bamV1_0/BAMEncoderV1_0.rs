//! BAM writer initialization, including the format-specific factory options.
#![allow(non_snake_case)]

use super::BAMCodecV1_0;
use crate::htsjdk::{
    beta::{
        codecs::reads::{bam::BAMEncoder, ReadsCodecUtils as Utils},
        io::bundle::{Bundle, BundleResourceError as Error},
        plugin::{reads::ReadsEncoderOptions, HtsEncoder, HtsVersion},
    },
    samtools::{FactorySAMFileWriter, SAMFileHeader, SAMFileWriterFactory, SAMRecord},
    utils::ValidationUtils,
};
use std::{ops::Deref, sync::Arc};

pub struct BAMEncoderV1_0 {
    base: BAMEncoder,
    writer: Option<FactorySAMFileWriter<'static>>,
}
impl BAMEncoderV1_0 {
    pub fn new(bundle: &Bundle, options: &ReadsEncoderOptions) -> Result<Self, Error> {
        Ok(Self {
            base: BAMEncoder::new(bundle, options)?,
            writer: None,
        })
    }
    pub fn setHeaderNullable(&mut self, header: Option<Arc<SAMFileHeader>>) -> Result<(), Error> {
        let header = ValidationUtils::nonNullNamed(header, "samFileHeader")?;
        let opts = self.getReadsEncoderOptions();
        let bam = opts.getBAMEncoderOptions();
        let mut factory = SAMFileWriterFactory::new();
        factory
            .setDeflaterFactory(bam.getDeflaterFactory())
            .map_err(Utils::writeError)?
            .setCompressionLevel(bam.getCompressionLevel())
            .setTempDirectory(Some(bam.getTemporaryDirectory().toPath()?))
            .setBufferSize(bam.getOutputBufferSize())
            .setUseAsyncIo(bam.isAsyncIO())
            .setAsyncOutputBufferSize(bam.getAsyncOutputBufferSize())
            .setMaxRecordsInRam(bam.getMaxRecordsInRAM());
        self.writer = Some(Utils::makeWriter(
            factory,
            self.getOutputBundle(),
            header,
            opts.isPreSorted(),
            true,
        )?);
        Ok(())
    }
    pub fn writeNullable(&mut self, record: Option<SAMRecord>) -> Result<(), Error> {
        let record = ValidationUtils::nonNullNamed(record, "record")?;
        let name = self.base.getDisplayName();
        let writer = self.writer.as_mut().ok_or_else(|| {
            Error::new(
                "java.lang.IllegalStateException",
                format!(
                    "A SAMFileHeader must be established before records can be written for {name}"
                ),
            )
        })?;
        writer.addAlignment(record).map_err(Utils::writeError)
    }
}
impl Deref for BAMEncoderV1_0 {
    type Target = BAMEncoder;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl HtsEncoder<SAMFileHeader, SAMRecord> for BAMEncoderV1_0 {
    fn getVersion(&self) -> HtsVersion {
        BAMCodecV1_0::VERSION_1
    }
    fn getFileFormat(&self) -> &str {
        self.base.getFileFormat()
    }
    fn getDisplayName(&self) -> &str {
        self.base.getDisplayName()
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
