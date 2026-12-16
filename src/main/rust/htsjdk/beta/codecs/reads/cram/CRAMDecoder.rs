//! CRAM plugin decoder. A caller must close a cursor before requesting
//! another one, even if the previous cursor ran to exhaustion.
#![allow(non_snake_case)]

use super::{CRAMCodec, CRAMDecoderOptions};
use crate::htsjdk::{
    beta::{
        codecs::reads::ReadsCodecUtils as Utils,
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Type},
        plugin::{
            interval::{HtsInterval, HtsIntervalUtils, HtsQuery, HtsQueryResult, HtsQueryRule},
            reads::{ReadsDecoderOptions, ReadsFormats, ReadsQuery},
            HtsDecoder, HtsVersion,
        },
    },
    samtools::{
        cram::r#ref::{CRAMReferenceSource, ReferenceSource},
        util::CloseableIterator,
        FactorySamReader, SAMFileHeader, SAMRecord, SAMRecordError, SamReader, SamReaderError,
        SamReaderFactory,
    },
    utils::ValidationUtils,
};

use std::sync::Arc;

type Cursor<'a> = HtsQueryResult<'a, SAMRecord, Error>;

pub struct CRAMIteratorMonitor<'a> {
    cursor: Box<dyn CloseableIterator<Item = Result<SAMRecord, Error>> + 'a>,
    active: &'a mut bool,
    name: &'a str,
}
impl CRAMIteratorMonitor<'_> {
    /// CloseableIterator has an infallible close method. This overload
    /// exposes the Java exception when the same monitor is closed twice.
    pub fn tryClose(&mut self) -> Result<(), Error> {
        if !*self.active {
            return Err(Error::new(
                "java.lang.IllegalStateException",
                format!("No outstanding iterator exists for {}", self.name),
            ));
        }
        *self.active = false;
        self.cursor.close();
        Ok(())
    }
}
impl Iterator for CRAMIteratorMonitor<'_> {
    type Item = Result<SAMRecord, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        self.cursor.next()
    }
}
impl CloseableIterator for CRAMIteratorMonitor<'_> {
    fn hasNext(&mut self) -> bool {
        self.cursor.hasNext()
    }
    fn close(&mut self) {
        let _ = self.tryClose();
    }
}

pub struct CRAMDecoder<const MAJOR: i32 = 3, const MINOR: i32 = 0> {
    bundle: Bundle,
    options: ReadsDecoderOptions,
    name: String,
    header: Option<Arc<SAMFileHeader>>,
    reader: FactorySamReader<'static>,
    active: bool,
}
impl<const MAJOR: i32, const MINOR: i32> CRAMDecoder<MAJOR, MINOR> {
    pub fn new(bundle: &Bundle, options: &ReadsDecoderOptions) -> Result<Self, Error> {
        let name = bundle
            .getOrThrow(Type::CT_ALIGNED_READS)?
            .getDisplayName()
            .to_owned();
        let input = Utils::bundleToSamInputResource(bundle, options)?;
        let mut factory = SamReaderFactory::makeDefault();
        Utils::readsDecoderOptionsToSamReaderFactory(options, &mut factory);
        factory.setReferenceSource(Some(Self::getCRAMReferenceSource(
            options.getCRAMDecoderOptions(),
        )?));
        let reader = factory
            .openResource(input)
            .map_err(|e| Error::new(e.className(), e.getMessage().unwrap_or_default()))?;
        Ok(Self {
            bundle: bundle.clone(),
            options: options.clone(),
            name,
            header: reader.retainedFileHeader(),
            reader,
            active: false,
        })
    }
    pub fn getInputBundle(&self) -> &Bundle {
        &self.bundle
    }
    pub fn getReadsDecoderOptions(&self) -> &ReadsDecoderOptions {
        &self.options
    }
    pub fn getCRAMReferenceSource(
        options: &CRAMDecoderOptions,
    ) -> Result<Box<dyn CRAMReferenceSource>, Error> {
        if let Some(source) = options.getReferenceSource() {
            Ok(Box::new(source))
        } else if let Some(path) = options.getReferencePath() {
            CRAMCodec::getCRAMReferenceSource(path)
        } else {
            Ok(ReferenceSource::getDefaultCRAMReferenceSource())
        }
    }
    fn monitor<'a>(
        &'a mut self,
        open: impl FnOnce(&'a mut FactorySamReader<'static>) -> Cursor<'a>,
    ) -> Result<CRAMIteratorMonitor<'a>, Error> {
        if self.active {
            return Err(Error::new(
                "java.lang.IllegalStateException",
                format!(
                    "The previous iterator must be closed before starting a new iterator on {}",
                    self.name
                ),
            ));
        }
        // Upstream flips this flag before invoking the supplier. A supplier
        // failure also leaves the decoder in the outstanding-iterator state.
        self.active = true;
        let cursor = open(&mut self.reader)?;
        Ok(CRAMIteratorMonitor {
            cursor,
            active: &mut self.active,
            name: &self.name,
        })
    }
    pub fn iteratorMonitor(&mut self) -> Result<CRAMIteratorMonitor<'_>, Error> {
        self.monitor(|r| Utils::records(r.iterator()))
    }
    pub fn queryNullable(
        &mut self,
        intervals: Option<&[&dyn HtsInterval]>,
        rule: Option<HtsQueryRule>,
    ) -> Cursor<'_> {
        let intervals = ValidationUtils::nonNullNamed(intervals, "intervals")?;
        let rule = ValidationUtils::nonNullNamed(rule, "queryRule")?;
        let dict = self.getHeader().map(|h| h.getSequenceDictionary());
        let query = HtsIntervalUtils::toQueryIntervalArrayNullable(Some(intervals), dict)
            .map_err(|e| Error::new(e.className(), e.getMessage()))?;
        Ok(Box::new(self.monitor(|r| {
            Utils::records(r.query(&query, rule == HtsQueryRule::CONTAINED))
        })?))
    }
    pub fn queryMateNullable(
        &mut self,
        rec: Option<&SAMRecord>,
    ) -> Result<Option<SAMRecord>, Error> {
        let rec = ValidationUtils::nonNullNamed(rec, "rec")?;
        let bad = |e: SAMRecordError| Error::new(e.className(), e.getMessage());
        if !rec.getReadPairedFlag() {
            return Err(Error::new(
                "java.lang.IllegalArgumentException",
                format!("queryMate called for unpaired read on {}.", self.name),
            ));
        }
        let first = rec.getFirstOfPairFlag().map_err(bad)?;
        if first == rec.getSecondOfPairFlag().map_err(bad)? {
            return Err(Error::new(
                "java.lang.IllegalArgumentException",
                format!(
                    "SAMRecord must be either first and second of pair, but not both ({}).",
                    self.name
                ),
            ));
        }
        let bundle = self.bundle.to_string();
        let mut it = if rec.getMateReferenceIndex().map_err(bad)?
            == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX
        {
            self.queryUnmapped()?
        } else {
            self.queryStart(
                Some(rec.getMateReferenceName()),
                i64::from(rec.getMateAlignmentStart()),
            )?
        };
        let result = (|| {
            let mut mate = None;
            while it.hasNext() {
                let Some(next) = it.next() else { break };
                let next = next?;
                let paired = next.getReadPairedFlag();
                if paired
                    && (if first {
                        next.getFirstOfPairFlag()
                    } else {
                        next.getSecondOfPairFlag()
                    })
                    .map_err(bad)?
                {
                    continue;
                }
                let name=rec.getReadName().ok_or_else(||Error::new("java.lang.NullPointerException","Cannot invoke \"String.equals(Object)\" because the return value of \"htsjdk.samtools.SAMRecord.getReadName()\" is null"))?;
                if Some(name) != next.getReadName() {
                    continue;
                }
                if !paired {
                    return Err(Error::new(
                        "htsjdk.samtools.SAMFormatException",
                        format!("Paired and unpaired reads with same name: {name} (on {bundle})"),
                    ));
                }
                if mate.is_some() {
                    let end = if first { "second" } else { "first" };
                    return Err(Error::new(
                        "htsjdk.samtools.SAMFormatException",
                        format!(
                            "Multiple SAMRecord with read name {name} for {end} end on {bundle}."
                        ),
                    ));
                }
                mate = Some(next);
            }
            Ok(mate)
        })();
        it.close();
        result
    }
}
impl<const MAJOR: i32, const MINOR: i32> HtsDecoder<SAMFileHeader, SAMRecord>
    for CRAMDecoder<MAJOR, MINOR>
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
    fn getHeader(&self) -> Option<&SAMFileHeader> {
        self.header
            .as_deref()
            .or_else(|| self.reader.getFileHeader())
    }
    fn close(&mut self) -> Result<(), Error> {
        self.reader.close().map_err(|e| match e {
            SamReaderError::Io(_) => Error::new(
                "htsjdk.beta.exception.HtsjdkIOException",
                "Failure closing CRAM reader stream",
            ),
            other => Utils::readError(other),
        })
    }
}
impl<const MAJOR: i32, const MINOR: i32> HtsQuery<SAMRecord> for CRAMDecoder<MAJOR, MINOR> {
    type Error = Error;
    fn iterator(&mut self) -> Cursor<'_> {
        Ok(Box::new(self.iteratorMonitor()?))
    }
    fn isQueryable(&self) -> bool {
        Utils::bundleContainsIndex(&self.bundle) && self.reader.isQueryable()
    }
    fn hasIndex(&self) -> bool {
        Utils::bundleContainsIndex(&self.bundle) && self.reader.hasIndex()
    }
    fn query(&mut self, intervals: &[&dyn HtsInterval], rule: HtsQueryRule) -> Cursor<'_> {
        self.queryNullable(Some(intervals), Some(rule))
    }
    fn queryStart(&mut self, name: Option<&str>, start: i64) -> Cursor<'_> {
        let name = ValidationUtils::nonNullNamed(name, "queryName")?;
        Ok(Box::new(self.monitor(|r| {
            let start = HtsIntervalUtils::toIntegerSafe(start)
                .map_err(|e| Error::new(e.className(), e.getMessage()))?;
            Utils::records(r.queryAlignmentStart(name, start))
        })?))
    }
}
impl<const MAJOR: i32, const MINOR: i32> ReadsQuery<SAMRecord> for CRAMDecoder<MAJOR, MINOR> {
    type Error = Error;
    fn queryUnmapped(&mut self) -> Cursor<'_> {
        Ok(Box::new(
            self.monitor(|r| Utils::records(r.queryUnmapped()))?,
        ))
    }
    fn queryMate(&mut self, rec: &SAMRecord) -> Result<Option<SAMRecord>, Error> {
        self.queryMateNullable(Some(rec))
    }
}
