//! htsget BAM decoding using a native or caller-supplied HTTP transport.
#![allow(non_snake_case)]
use crate::htsjdk::{
    beta::{
        codecs::reads::{htsget::HtsgetBAMDecoder, ReadsCodecUtils as Utils},
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType},
        plugin::{
            interval::{
                HtsInterval, HtsIntervalError, HtsIntervalUtils, HtsQuery, HtsQueryResult,
                HtsQueryRule,
            },
            reads::{ReadsDecoderOptions, ReadsQuery},
            HtsDecoder, HtsVersion,
        },
    },
    samtools::{
        util::{BlockGunzipper, HttpTransport, NativeHttpTransport},
        DefaultSAMRecordFactory, HtsgetBAMFileReader, SAMFileHeader, SAMRecord, SamReaderError,
        ValidationStringency,
    },
};
use std::{ops::Deref, sync::Arc};

fn intervalError(e: HtsIntervalError) -> Error {
    Error::new(e.className(), e.getMessage())
}

pub struct HtsgetBAMDecoderV1_2 {
    base: HtsgetBAMDecoder,
    reader: HtsgetBAMFileReader,
}
impl HtsgetBAMDecoderV1_2 {
    pub fn new(bundle: &Bundle, options: &ReadsDecoderOptions) -> Result<Self, Error> {
        Self::withTransport(bundle, options, Arc::new(NativeHttpTransport))
    }
    pub(crate) fn withTransport(
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
        transport: Arc<dyn HttpTransport>,
    ) -> Result<Self, Error> {
        let base = HtsgetBAMDecoder::new(bundle, options)?;
        let resource = bundle.getOrThrow(BundleResourceType::CT_ALIGNED_READS)?;
        // Java probes presence and then asks the resource for the current
        // path. A caller-supplied resource may return a different value.
        if resource.getIOPath().is_none() {
            return Err(Error::new("java.lang.IllegalArgumentException",format!("Htsget requires an IOPath input resource. The bundle resource {} doesn't contain the required IOPath.",resource.getDisplayName())));
        }
        let current_path = || {
            resource
                .getIOPath()
                .ok_or_else(|| Error::new("java.util.NoSuchElementException", "No value present"))
        };
        // The plugin stores decoder options but explicitly constructs the
        // reader with eager decoding, default validation and synchronous I/O.
        let reader = HtsgetBAMFileReader::withTransport(
            current_path()?.getURI(),
            true,
            ValidationStringency::DEFAULT_STRINGENCY,
            Arc::new(DefaultSAMRecordFactory::new()),
            false,
            BlockGunzipper::getDefaultInflaterFactory(),
            transport,
        )
        .map_err(|e| match e {
            SamReaderError::Io(cause) => match current_path() {
                Ok(path) => Error::io(
                    format!(
                        "Failure opening Htsget reader on {}",
                        path.getRawInputString()
                    ),
                    cause,
                ),
                Err(error) => error,
            },
            other => Utils::readError(other),
        })?;
        Ok(Self { base, reader })
    }
    pub(crate) fn queryNullable(
        &mut self,
        intervals: Option<&[&dyn HtsInterval]>,
        rule: Option<HtsQueryRule>,
    ) -> HtsQueryResult<'_, SAMRecord, Error> {
        let locations =
            HtsIntervalUtils::toLocatableListNullable(intervals).map_err(intervalError)?;
        let intervals = locations
            .iter()
            .map(|v| v.toInterval().map_err(intervalError))
            .collect::<Result<Vec<_>, _>>()?;
        Utils::records(
            self.reader
                .queryIntervals(&intervals, rule == Some(HtsQueryRule::CONTAINED)),
        )
    }
}
impl Deref for HtsgetBAMDecoderV1_2 {
    type Target = HtsgetBAMDecoder;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl HtsDecoder<SAMFileHeader, SAMRecord> for HtsgetBAMDecoderV1_2 {
    fn getVersion(&self) -> HtsVersion {
        self.base.getVersion()
    }
    fn getFileFormat(&self) -> &str {
        self.base.getFileFormat()
    }
    fn getDisplayName(&self) -> &str {
        self.base.getDisplayName()
    }
    fn getHeader(&self) -> Option<&SAMFileHeader> {
        Some(self.reader.getFileHeader())
    }
    fn close(&mut self) -> Result<(), Error> {
        self.reader.close().map_err(Utils::readError)
    }
}
impl HtsQuery<SAMRecord> for HtsgetBAMDecoderV1_2 {
    type Error = Error;
    fn iterator(&mut self) -> HtsQueryResult<'_, SAMRecord, Error> {
        Utils::records(self.reader.getIterator())
    }
    fn isQueryable(&self) -> bool {
        self.reader.isQueryable()
    }
    fn hasIndex(&self) -> bool {
        self.reader.hasIndex()
    }
    fn queryString(&mut self, _text: &str) -> HtsQueryResult<'_, SAMRecord, Error> {
        Err(Utils::unsupported("query(string) not implemented"))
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
        let position = HtsIntervalUtils::toIntegerSafe(start).map_err(intervalError)?;
        Utils::records(
            self.reader
                .queryAlignmentStart(name.unwrap_or_default(), position),
        )
    }
}
impl ReadsQuery<SAMRecord> for HtsgetBAMDecoderV1_2 {
    type Error = Error;
    fn queryUnmapped(&mut self) -> HtsQueryResult<'_, SAMRecord, Error> {
        Utils::records(self.reader.queryUnmapped())
    }
    fn queryMate(&mut self, _rec: &SAMRecord) -> Result<Option<SAMRecord>, Error> {
        Err(Utils::unsupported(
            "queryMate not implemented for htsget BAM reader",
        ))
    }
}
