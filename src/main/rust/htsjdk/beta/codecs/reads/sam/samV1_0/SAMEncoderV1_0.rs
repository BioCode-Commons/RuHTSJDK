//! SAM writer opened lazily when the caller supplies a header.
#![allow(non_snake_case)]

use super::SAMCodecV1_0;
use crate::htsjdk::{
    beta::{
        codecs::reads::{sam::SAMEncoder, ReadsCodecUtils as Utils},
        io::bundle::{Bundle, BundleResourceError as Error},
        plugin::{reads::ReadsEncoderOptions, HtsEncoder, HtsVersion},
    },
    samtools::{FactorySAMFileWriter, SAMFileHeader, SAMFileWriterFactory, SAMRecord},
};
use std::{ops::Deref, sync::Arc};

pub struct SAMEncoderV1_0 {
    base: SAMEncoder,
    writer: Option<FactorySAMFileWriter<'static>>,
}
impl SAMEncoderV1_0 {
    pub fn new(bundle: &Bundle, options: &ReadsEncoderOptions) -> Result<Self, Error> {
        Ok(Self {
            base: SAMEncoder::new(bundle, options)?,
            writer: None,
        })
    }
    fn getSAMFileWriter(
        &self,
        opts: &ReadsEncoderOptions,
        header: Arc<SAMFileHeader>,
    ) -> Result<FactorySAMFileWriter<'static>, Error> {
        Utils::makeWriter(
            SAMFileWriterFactory::new(),
            self.getOutputBundle(),
            self.getDisplayName(),
            header,
            opts.isPreSorted(),
            false,
        )
    }
}
impl Deref for SAMEncoderV1_0 {
    type Target = SAMEncoder;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl HtsEncoder<SAMFileHeader, SAMRecord> for SAMEncoderV1_0 {
    fn getVersion(&self) -> HtsVersion {
        SAMCodecV1_0::VERSION_1
    }
    fn getFileFormat(&self) -> &str {
        self.base.getFileFormat()
    }
    fn getDisplayName(&self) -> &str {
        self.base.getDisplayName()
    }
    fn setHeader(&mut self, header: Arc<SAMFileHeader>) -> Result<(), Error> {
        self.writer = Some(self.getSAMFileWriter(self.getReadsEncoderOptions(), header)?);
        Ok(())
    }
    fn write(&mut self, record: SAMRecord) -> Result<(), Error> {
        let name = self.base.getDisplayName();
        let writer=self.writer.as_mut().ok_or_else(||Error::new("java.lang.IllegalStateException",format!("A SAMFileHeader must be established before a SAM writer can be established {name}")))?;
        writer.addAlignment(record).map_err(Utils::writeError)
    }
    fn close(&mut self) -> Result<(), Error> {
        if let Some(writer) = &mut self.writer {
            writer.close().map_err(Utils::writeError)?;
        }
        Ok(())
    }
}
