//! Sequential SAM reader. SAM does not support index queries.
#![allow(non_snake_case)]

use super::SAMCodecV1_0;
use crate::htsjdk::{
    beta::{
        codecs::reads::{sam::SAMDecoder, ReadsCodecUtils as Utils},
        io::bundle::{Bundle, BundleResourceError as Error},
        plugin::{
            interval::{HtsQuery, HtsQueryResult},
            reads::{ReadsDecoderOptions, ReadsQuery},
            HtsDecoder, HtsVersion,
        },
    },
    samtools::{FactorySamReader, SAMFileHeader, SAMRecord, SamReader, SamReaderFactory},
};
use std::{ops::Deref, sync::Arc};

pub struct SAMDecoderV1_0 {
    base: SAMDecoder,
    header: Option<Arc<SAMFileHeader>>,
    reader: FactorySamReader<'static>,
}
impl SAMDecoderV1_0 {
    pub fn new(bundle: &Bundle, options: &ReadsDecoderOptions) -> Result<Self, Error> {
        let base = SAMDecoder::new(bundle, options)?;
        let reader = Utils::getSamReader(bundle, options, &mut SamReaderFactory::makeDefault())?;
        Ok(Self {
            base,
            header: reader.retainedFileHeader(),
            reader,
        })
    }
    fn notQueryable(&self) -> Error {
        Error::new(
            "java.lang.IllegalArgumentException",
            format!("This decoder is not queryable: {}", self.getDisplayName()),
        )
    }
}
impl Deref for SAMDecoderV1_0 {
    type Target = SAMDecoder;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl HtsDecoder<SAMFileHeader, SAMRecord> for SAMDecoderV1_0 {
    fn getVersion(&self) -> HtsVersion {
        SAMCodecV1_0::VERSION_1
    }
    fn getFileFormat(&self) -> &str {
        self.base.getFileFormat()
    }
    fn getDisplayName(&self) -> &str {
        self.base.getDisplayName()
    }
    fn getHeader(&self) -> Option<&SAMFileHeader> {
        self.header
            .as_deref()
            .or_else(|| self.reader.getFileHeader())
    }
    fn close(&mut self) -> Result<(), Error> {
        Utils::closeReader(&mut self.reader, self.base.getInputBundle())
    }
}
impl HtsQuery<SAMRecord> for SAMDecoderV1_0 {
    type Error = Error;
    fn iterator(&mut self) -> HtsQueryResult<'_, SAMRecord, Error> {
        Utils::records(self.reader.iterator())
    }
    fn isQueryable(&self) -> bool {
        false
    }
    fn hasIndex(&self) -> bool {
        false
    }
}
impl ReadsQuery<SAMRecord> for SAMDecoderV1_0 {
    type Error = Error;
    fn queryUnmapped(&mut self) -> HtsQueryResult<'_, SAMRecord, Error> {
        Err(self.notQueryable())
    }
    fn queryMate(&mut self, _record: &SAMRecord) -> Result<Option<SAMRecord>, Error> {
        Err(self.notQueryable())
    }
}
