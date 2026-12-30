//! Bridge between plugin bundles and native SAM readers.
#![allow(non_snake_case)]

use crate::htsjdk::{
    beta::{
        codecs::reads::bam::BAMDecoderOptions,
        io::bundle::{Bundle, BundleResourceError as Error, BundleResourceType as Type},
        plugin::{interval::HtsQueryResult, reads::ReadsDecoderOptions},
    },
    samtools::{
        util::{CloseableIterator, IteratorError},
        FactorySAMFileWriter, FactorySamReader, SAMFileHeader, SAMFileWriterFactory, SAMRecord,
        SAMWriterError, SamInputResource, SamReadIterator, SamReader, SamReaderError,
        SamReaderFactory, SamReaderFactoryOption as Opt,
    },
};
use std::sync::Arc;

type Result<T> = std::result::Result<T, Error>;

fn no_value() -> Error {
    Error::new("java.util.NoSuchElementException", "No value present")
}

struct Records<'r>(SamReadIterator<'r>);
impl Iterator for Records<'_> {
    type Item = Result<SAMRecord>;
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|r| r.map_err(ReadsCodecUtils::readError))
    }
}
impl CloseableIterator for Records<'_> {
    fn hasNext(&mut self) -> bool {
        self.0.hasNext()
    }
    fn close(&mut self) {
        self.0.close();
    }
    fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        self.0.remove()
    }
}

pub struct ReadsCodecUtils;
impl ReadsCodecUtils {
    pub(crate) fn readError(e: SamReaderError) -> Error {
        Error::withOptionalMessage(e.className(), e.getMessage())
    }
    pub(crate) fn writeError(e: SAMWriterError) -> Error {
        Error::withOptionalMessage(e.className(), e.getMessage())
    }
    pub(crate) fn records(
        it: std::result::Result<SamReadIterator<'_>, SamReaderError>,
    ) -> HtsQueryResult<'_, SAMRecord, Error> {
        Ok(Box::new(Records(it.map_err(Self::readError)?)))
    }
    pub(crate) fn closeReader(reader: &mut FactorySamReader<'_>, bundle: &Bundle) -> Result<()> {
        reader.close().map_err(|e| match e {
            SamReaderError::Io(_) => Error::new(
                "htsjdk.beta.exception.HtsjdkIOException",
                format!("Exception closing reader for {bundle}"),
            ),
            other => Self::readError(other),
        })
    }
    /// SAM and BAM make the same decisions for index and checksum resources.
    pub(crate) fn makeWriter(
        mut factory: SAMFileWriterFactory,
        bundle: &Bundle,
        display_name: &str,
        header: Arc<SAMFileHeader>,
        presorted: bool,
        bam: bool,
    ) -> Result<FactorySAMFileWriter<'static>> {
        let reads = bundle.getOrThrow(Type::CT_ALIGNED_READS)?;
        let index = bundle.get(Type::CT_READS_INDEX);
        let md5 = bundle.get(Type::CT_MD5);
        if let Some(index) = index {
            if index.getIOPath().is_none() {
                return Err(Self::unsupported(
                    "Writing a BAM index to a stream is not yet supported",
                ));
            }
            factory.setCreateIndex(true);
        }
        if md5.is_some() {
            return Err(Self::unsupported(format!(
                "Specifying an an MD5 resource name not yet implemented on {display_name}"
            )));
        }
        // The presence test and value lookup are separate calls on a
        // live resource. The path may change or disappear between them.
        if reads.getIOPath().is_some() {
            let output = reads.getIOPath().ok_or_else(no_value)?.toPath()?;
            if bam {
                factory.makeBAMWriter(header, presorted, output)
            } else {
                factory.makeSAMWriter(header, presorted, output)
            }
        } else {
            let output = reads.getOutputStream()?.ok_or_else(no_value)?;
            if bam {
                factory.makeBAMWriterToStream(header, presorted, output)
            } else {
                factory.makeSAMWriterToStream(header, presorted, output)
            }
        }
        .map_err(Self::writeError)
    }
    pub(crate) fn unsupported(message: impl Into<String>) -> Error {
        Error::new(
            "htsjdk.beta.exception.HtsjdkUnsupportedOperationException",
            message,
        )
    }
    pub fn bundleToSamInputResource(
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
    ) -> Result<SamInputResource<'static>> {
        let mut resource = Self::readsToSamInputResource(bundle, Type::CT_ALIGNED_READS, options)?;
        Self::indexToSamInputResource(bundle, Type::CT_READS_INDEX, options, &mut resource)?;
        Ok(resource)
    }
    pub fn readsDecoderOptionsToSamReaderFactory(
        options: &ReadsDecoderOptions,
        factory: &mut SamReaderFactory,
    ) {
        factory
            .setValidationStringency(options.getValidationStringency())
            .setOption(Opt::EAGERLY_DECODE, options.isDecodeEagerly())
            .setOption(
                Opt::CACHE_FILE_BASED_INDEXES,
                options.isFileBasedIndexCached(),
            )
            .setOption(Opt::DONT_MEMORY_MAP_INDEX, !options.isMemoryMapIndexes());
    }
    pub fn bundleContainsIndex(bundle: &Bundle) -> bool {
        bundle.get(Type::CT_READS_INDEX).is_some()
    }
    pub fn assertBundleContainsIndex(bundle: &Bundle) -> Result<()> {
        if !Self::bundleContainsIndex(bundle) {
            return Err(Error::new(
                "java.lang.IllegalArgumentException",
                format!("To make index queries, an index resource must be provided in the resource bundle: {bundle}"),
            ));
        }
        Ok(())
    }
    pub fn getSamReader(
        bundle: &Bundle,
        options: &ReadsDecoderOptions,
        factory: &mut SamReaderFactory,
    ) -> Result<FactorySamReader<'static>> {
        let resource = Self::bundleToSamInputResource(bundle, options)?;
        Self::readsDecoderOptionsToSamReaderFactory(options, factory);
        Self::bamDecoderOptionsToSamReaderFactory(factory, options.getBAMDecoderOptions());
        factory
            .openResource(resource)
            .map_err(|e| Error::new(e.className(), e.to_string()))
    }
    pub fn bamDecoderOptionsToSamReaderFactory(
        factory: &mut SamReaderFactory,
        options: &BAMDecoderOptions,
    ) {
        factory
            .inflaterFactory(options.getInflaterFactory())
            .setUseAsyncIo(options.isAsyncIO())
            .setOption(
                Opt::VALIDATE_CRC_CHECKSUMS,
                options.isValidateCRCChecksums(),
            );
    }
    fn readsToSamInputResource(
        bundle: &Bundle,
        content_type: &str,
        options: &ReadsDecoderOptions,
    ) -> Result<SamInputResource<'static>> {
        let input = bundle.getOrThrow(content_type)?;
        if !input.hasInputType() {
            return Err(Error::new(
                "java.lang.IllegalArgumentException",
                format!("The provided {content_type} resource ({input}) must be a readable/input resource"),
            ));
        }
        if input.hasSeekableStream() {
            if input.getIOPath().is_some() {
                let wrap = options.getReadsChannelTransformer().is_some();
                let path = input.getIOPath().ok_or_else(no_value)?.toPath()?;
                if wrap {
                    let transform = options
                        .getReadsChannelTransformer()
                        .ok_or_else(no_value)?
                        .clone();
                    return Ok(SamInputResource::ofPathWithWrapper(path, move |file| {
                        transform(Box::new(file))
                    }));
                }
                return Ok(SamInputResource::ofPath(path));
            }
            if input.getSeekableStream()?.is_some() {
                return Ok(SamInputResource::ofOwnedSeekableStream(
                    input.getSeekableStream()?.ok_or_else(no_value)?,
                ));
            }
        }
        Ok(SamInputResource::ofOwnedInputStream(
            input.getDecoderInputStream()?.ok_or_else(no_value)?,
        ))
    }
    fn indexToSamInputResource(
        bundle: &Bundle,
        content_type: &str,
        options: &ReadsDecoderOptions,
        resource: &mut SamInputResource<'static>,
    ) -> Result<()> {
        let Some(index) = bundle.get(content_type) else {
            return Ok(());
        };
        // The Java implementation checks for an IOPath twice. In particular,
        // a stand-alone stream resource is never attached as an index.
        if index.getIOPath().is_none() {
            return Ok(());
        }
        if index.getIOPath().is_some() {
            if options.getIndexChannelTransformer().is_some() {
                // The wrapped input is constructed and discarded unopened.
                // Only the plain index path is attached, and the transform
                // does not run, even when the decoder opens the index.
                index.getIOPath().ok_or_else(no_value)?.toPath()?;
                options.getIndexChannelTransformer().ok_or_else(no_value)?;
                resource.indexPath(index.getIOPath().ok_or_else(no_value)?.toPath()?);
            } else if index.getSeekableStream()?.is_some() {
                resource.indexSeekableStream(index.getSeekableStream()?.ok_or_else(no_value)?);
            } else if index.getInputStream()?.is_some() {
                resource.indexInputStream(index.getInputStream()?.ok_or_else(no_value)?);
            }
        }
        Ok(())
    }
}
