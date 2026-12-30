//! VCF plugin decoding through the Tribble reader and its native index.
#![allow(non_snake_case)]
use super::VariantsCodecUtils as Utils;
use crate::htsjdk::{
    beta::{
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Resource},
        plugin::{
            interval::{
                HtsInterval, HtsIntervalError, HtsIntervalUtils, HtsQuery, HtsQueryResult,
                HtsQueryRule,
            },
            variants::{VariantsDecoder, VariantsDecoderOptions, VariantsFormats},
            HtsDecoder, HtsVersion,
        },
    },
    io::IOPath,
    samtools::util::{CloseableIterator, IteratorError},
    tribble::{AbstractFeatureReader, CloseableTribbleIterator, FeatureReader},
    variant::{
        variantcontext::VariantContext as VC,
        vcf::{VCF3Codec, VCFCodec as TextCodec, VCFHeader},
    },
};
use std::sync::Arc;
type Query<'a> = HtsQueryResult<'a, VC, Error>;
type Reader = Box<dyn FeatureReader<Record = VC, Header = Arc<VCFHeader>>>;

/// The concrete version modules specialize this implementation. The two
/// VCF 3 versions use VCF3Codec and the VCF 4 versions use VCFCodec.
pub struct VCFDecoder<const MAJOR: i32, const MINOR: i32> {
    bundle: Bundle,
    options: VariantsDecoderOptions,
    display: String,
    reader: Reader,
    queryable: bool,
}

impl<const MAJOR: i32, const MINOR: i32> VCFDecoder<MAJOR, MINOR> {
    pub fn new(bundle: &Bundle, options: &VariantsDecoderOptions) -> Result<Self, Error> {
        let display = bundle
            .getOrThrow(Resource::CT_VARIANT_CONTEXTS)?
            .getDisplayName()
            .to_owned();
        let mut reader = Self::getVCFReader(bundle, &display)?;
        let queryable = Utils::bundleContainsIndex(bundle)
            && reader
                .isQueryable()
                .map_err(|e| Utils::convert(e, "Exception opening VCF index"))?;
        Ok(Self {
            bundle: bundle.clone(),
            options: options.clone(),
            display,
            reader,
            queryable,
        })
    }

    fn getVCFReader(bundle: &Bundle, display: &str) -> Result<Reader, Error> {
        let resource = bundle.getOrThrow(Resource::CT_VARIANT_CONTEXTS)?;
        if !resource.hasInputType() {
            return Err(Utils::argument(format!(
                "The provided {} resource ({resource}) must be a readable/input resource",
                Resource::CT_VARIANT_CONTEXTS
            )));
        }
        // A resource may supply a different path on the second lookup.
        // Java checks presence before asking for the path itself.
        if resource.getIOPath().is_none() {
            return Err(Utils::unsupported("VCF reader from stream not implemented"));
        }
        let variants = resource
            .getIOPath()
            .ok_or_else(|| Error::new("java.util.NoSuchElementException", "No value present"))?;
        let index = Self::getIndexIOPath(bundle)?;
        let uri = variants.getURIString();
        let index = index.map(IOPath::getURIString);
        // ParsingUtils bypasses channel transformers on local paths and file URIs.
        if MAJOR == 3 {
            AbstractFeatureReader::getFeatureReaderWithOptions(
                uri,
                index,
                VCF3Codec::new(),
                index.is_some(),
            )
        } else {
            AbstractFeatureReader::getFeatureReaderWithOptions(
                uri,
                index,
                TextCodec::new(),
                index.is_some(),
            )
        }
        .map_err(|e| {
            Utils::convert(
                e,
                format!("Exception creating variant context iterator for {display}"),
            )
        })
    }

    fn getIndexIOPath(bundle: &Bundle) -> Result<Option<&dyn IOPath>, Error> {
        let Some(index) = bundle.get(Resource::CT_VARIANTS_INDEX) else {
            return Ok(None);
        };
        if !index.hasInputType() {
            return Err(Utils::argument(format!(
                "The provided {} index resource ({index}) must be a readable/input resource",
                Resource::CT_VARIANTS_INDEX
            )));
        }
        if index.getIOPath().is_none() {
            return Err(Utils::unsupported(
                "Reading a VCF index from a stream not implemented",
            ));
        }
        Ok(index.getIOPath())
    }
    pub fn getInputBundle(&self) -> &Bundle {
        &self.bundle
    }
    pub fn getReadsDecoderOptions(&self) -> &VariantsDecoderOptions {
        &self.options
    }
    /// Mutate the options shared with the creator of this decoder.
    pub fn getReadsDecoderOptionsMut(&mut self) -> &mut VariantsDecoderOptions {
        &mut self.options
    }
    fn interval_error(e: HtsIntervalError) -> Error {
        Error::new(e.className(), e.getMessage())
    }
}
impl<const MAJOR: i32, const MINOR: i32> VariantsDecoder for VCFDecoder<MAJOR, MINOR> {
    fn tryIsQueryable(&self) -> Result<bool, Error> {
        Utils::assertBundleContainsIndex(&self.bundle)?;
        Ok(self.queryable)
    }
    fn tryHasIndex(&self) -> Result<bool, Error> {
        self.tryIsQueryable()
    }
}

impl<const MAJOR: i32, const MINOR: i32> HtsDecoder<VCFHeader, VC> for VCFDecoder<MAJOR, MINOR> {
    fn getFileFormat(&self) -> &str {
        VariantsFormats::VCF
    }
    fn getVersion(&self) -> HtsVersion {
        HtsVersion::new(MAJOR, MINOR, 0)
    }
    fn getDisplayName(&self) -> &str {
        &self.display
    }
    fn getHeader(&self) -> Option<&VCFHeader> {
        self.reader.getHeader().map(Arc::as_ref)
    }
    fn close(&mut self) -> Result<(), Error> {
        self.reader.close().map_err(|e| {
            Utils::convert(
                e,
                format!("Exception closing input stream {} for", self.display),
            )
        })
    }
}

impl<const MAJOR: i32, const MINOR: i32> HtsQuery<VC> for VCFDecoder<MAJOR, MINOR> {
    type Error = Error;
    fn iterator(&mut self) -> Query<'_> {
        let cursor = self.reader.iterator().map_err(|e| {
            Utils::convert(
                e,
                format!(
                    "Exception creating variant context iterator for {}",
                    self.display
                ),
            )
        })?;
        Ok(Box::new(Variants(cursor)))
    }
    fn isQueryable(&self) -> bool {
        self.queryable
    }
    fn hasIndex(&self) -> bool {
        self.queryable
    }
    fn query(&mut self, intervals: &[&dyn HtsInterval], rule: HtsQueryRule) -> Query<'_> {
        if intervals.is_empty() {
            return Err(Utils::argument("interval list must contain intervals"));
        }
        Utils::assertBundleContainsIndex(&self.bundle)?;
        if intervals.len() > 1 {
            return Err(Utils::unsupported(format!(
                "query for lists not yet implemented for decoder {}",
                self.display
            )));
        }
        if rule != HtsQueryRule::OVERLAPPING {
            return Err(Utils::unsupported(format!(
                "query for contained intervals not implemented for this decoder {}",
                self.display
            )));
        }
        let interval = HtsIntervalUtils::toLocatable(intervals[0])
            .toInterval()
            .map_err(Self::interval_error)?;
        let cursor = self.reader.queryLocus(&interval).map_err(|e| {
            Utils::convert(
                e,
                format!("Exception processing query on VCFDecoder {}", self.display),
            )
        })?;
        Ok(Box::new(Variants(cursor)))
    }
    fn queryString(&mut self, query: &str) -> Query<'_> {
        Utils::assertBundleContainsIndex(&self.bundle)?;
        self.queryStart(Some(query), 1)
    }
    fn queryStart(&mut self, query_name: Option<&str>, start: i64) -> Query<'_> {
        let name = query_name.ok_or_else(|| Utils::argument("queryName cannot be null."))?;
        if !self.tryIsQueryable()? {
            return Err(Utils::argument(format!(
                "Decoder {} is not queryable",
                self.display
            )));
        }
        let header = self.getHeader().ok_or_else(|| {
            Utils::exception(format!(
                "A valid VCF header is required to execute a query, but is not present: {}.",
                self.display
            ))
        })?;
        let dictionary = header
            .getSequenceDictionary()
            .map_err(|e| Error::new(e.className(), e.getMessage()))?
            .ok_or_else(|| {
                Utils::exception(format!(
                    "No  sequence dictionary is present in the input: {}.",
                    self.display
                ))
            })?;
        let record = dictionary.getSequence(name).ok_or_else(|| {
            Utils::exception(format!(
                "The query name {name} is not present in the dictionary provided in the input: {}.",
                self.display
            ))
        })?;
        let start = HtsIntervalUtils::toIntegerSafe(start).map_err(Self::interval_error)?;
        let cursor = self
            .reader
            .query(name, start, record.getSequenceLength())
            .map_err(|e| Utils::convert(e, "Exception processing queryStart on VCFDecoder"))?;
        Ok(Box::new(Variants(cursor)))
    }
}

struct Variants<'a>(Box<dyn CloseableTribbleIterator<VC> + 'a>);
impl Iterator for Variants<'_> {
    type Item = Result<VC, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|result| {
            result.map_err(|e| Utils::convert(e, "Exception decoding variant context"))
        })
    }
}
impl CloseableIterator for Variants<'_> {
    fn hasNext(&mut self) -> bool {
        self.0.hasNext()
    }
    fn close(&mut self) {
        self.0.close();
    }
    fn remove(&mut self) -> Result<(), IteratorError> {
        self.0.remove()
    }
}
