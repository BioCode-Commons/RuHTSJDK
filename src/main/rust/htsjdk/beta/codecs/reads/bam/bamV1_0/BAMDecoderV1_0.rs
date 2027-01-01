//! BAM decoding with bundle-gated index access.
#![allow(non_snake_case)]

use super::BAMCodecV1_0;
use crate::htsjdk::{
    beta::{
        codecs::reads::{bam::BAMDecoder, ReadsCodecUtils as Utils},
        io::bundle::{Bundle, BundleResourceError as Error},
        plugin::{
            interval::{HtsInterval, HtsIntervalUtils, HtsQuery, HtsQueryResult, HtsQueryRule},
            reads::{ReadsDecoderOptions, ReadsQuery},
            HtsDecoder, HtsVersion,
        },
    },
    samtools::{FactorySamReader, SAMFileHeader, SAMRecord, SamReader, SamReaderFactory},
    utils::ValidationUtils,
};
use std::{ops::Deref, sync::Arc};

pub struct BAMDecoderV1_0 {
    base: BAMDecoder,
    header: Option<Arc<SAMFileHeader>>,
    reader: FactorySamReader<'static>,
}
impl BAMDecoderV1_0 {
    pub fn new(bundle: &Bundle, options: &ReadsDecoderOptions) -> Result<Self, Error> {
        let base = BAMDecoder::new(bundle, options)?;
        let reader = Utils::getSamReader(bundle, options, &mut SamReaderFactory::makeDefault())?;
        Ok(Self {
            base,
            header: reader.retainedFileHeader(),
            reader,
        })
    }
    pub(crate) fn queryNullable(
        &mut self,
        intervals: Option<&[&dyn HtsInterval]>,
        rule: Option<HtsQueryRule>,
    ) -> HtsQueryResult<'_, SAMRecord, Error> {
        let intervals = ValidationUtils::nonNullNamed(intervals, "intervals")?;
        let rule = ValidationUtils::nonNullNamed(rule, "queryRule")?;
        Utils::assertBundleContainsIndex(self.getInputBundle())?;
        let dictionary = self
            .getHeader()
            .map(|header| header.getSequenceDictionary());
        let intervals = HtsIntervalUtils::toQueryIntervalArrayNullable(Some(intervals), dictionary)
            .map_err(|e| Error::new(e.className(), e.getMessage()))?;
        Utils::records(
            self.reader
                .query(&intervals, rule == HtsQueryRule::CONTAINED),
        )
    }
    pub(crate) fn queryMateNullable(
        &mut self,
        record: Option<&SAMRecord>,
    ) -> Result<Option<SAMRecord>, Error> {
        let record = ValidationUtils::nonNullNamed(record, "samRecord")?;
        Utils::assertBundleContainsIndex(self.getInputBundle())?;
        self.reader.queryMate(record).map_err(Utils::readError)
    }
}
impl Deref for BAMDecoderV1_0 {
    type Target = BAMDecoder;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl HtsDecoder<SAMFileHeader, SAMRecord> for BAMDecoderV1_0 {
    fn getVersion(&self) -> HtsVersion {
        BAMCodecV1_0::VERSION_1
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
impl HtsQuery<SAMRecord> for BAMDecoderV1_0 {
    type Error = Error;
    fn iterator(&mut self) -> HtsQueryResult<'_, SAMRecord, Error> {
        Utils::records(self.reader.iterator())
    }
    fn isQueryable(&self) -> bool {
        Utils::bundleContainsIndex(self.getInputBundle()) && self.reader.isQueryable()
    }
    fn hasIndex(&self) -> bool {
        Utils::bundleContainsIndex(self.getInputBundle()) && self.reader.hasIndex()
    }
    fn query(
        &mut self,
        intervals: &[&dyn HtsInterval],
        rule: HtsQueryRule,
    ) -> HtsQueryResult<'_, SAMRecord, Error> {
        self.queryNullable(Some(intervals), Some(rule))
    }
    fn queryStart(
        &mut self,
        name: Option<&str>,
        start: i64,
    ) -> HtsQueryResult<'_, SAMRecord, Error> {
        let name = ValidationUtils::nonNullNamed(name, "queryName")?;
        Utils::assertBundleContainsIndex(self.getInputBundle())?;
        let start = HtsIntervalUtils::toIntegerSafe(start)
            .map_err(|e| Error::new(e.className(), e.getMessage()))?;
        Utils::records(self.reader.queryAlignmentStart(name, start))
    }
}
impl ReadsQuery<SAMRecord> for BAMDecoderV1_0 {
    type Error = Error;
    fn queryUnmapped(&mut self) -> HtsQueryResult<'_, SAMRecord, Error> {
        Utils::assertBundleContainsIndex(self.getInputBundle())?;
        Utils::records(self.reader.queryUnmapped())
    }
    fn queryMate(&mut self, record: &SAMRecord) -> Result<Option<SAMRecord>, Error> {
        self.queryMateNullable(Some(record))
    }
}
