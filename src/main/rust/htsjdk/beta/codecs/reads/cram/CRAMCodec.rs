//! Common signature, extension and FASTA reference handling for CRAM codecs.
#![allow(non_snake_case)]

use crate::htsjdk::{
    beta::{
        codecs::hapref::fasta::FASTADecoderV1_0,
        io::bundle::{BundleResourceError as Error, SignatureStream},
        plugin::{
            reads::ReadsFormats,
            registry::{HaploidReferenceResolver, HtsDefaultRegistry},
        },
    },
    io::IOPath,
    samtools::{
        cram::r#ref::{CRAMReferenceSource, ReferenceSource},
        util::FileExtensions,
    },
};
use std::sync::Arc;

#[derive(Debug, Default, Clone, Copy)]
pub struct CRAMCodec;
impl CRAMCodec {
    pub fn getFileFormat(&self) -> &'static str {
        ReadsFormats::CRAM
    }
    pub fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        Ok(path.hasExtension(FileExtensions::CRAM)?)
    }
    pub fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
        signature: &str,
    ) -> Result<bool, Error> {
        let n = signature.len();
        let mut bytes = vec![0; n];
        if stream.readInto(&mut bytes, 0, n).ok() != Some(n as i32) {
            return Err(Error::new(
                "htsjdk.beta.exception.HtsjdkIOException",
                format!("Failure reading content from stream for {source}"),
            ));
        }
        Ok(bytes == signature.as_bytes())
    }
    /// Resolve the registered FASTA decoder and transfer its file to the
    /// reference source so indexed access and cached state remain available.
    pub(crate) fn getCRAMReferenceSource(
        path: Arc<dyn IOPath + Send + Sync>,
    ) -> Result<Box<dyn CRAMReferenceSource>, Error> {
        let resolver = HtsDefaultRegistry::getHaploidReferenceResolver();
        let bundle = HaploidReferenceResolver::referenceBundleFromSharedFastaPath(path.clone())?;
        let decoder = resolver
            .getHaploidReferenceDecoderFromBundle(&bundle)?
            .intoAny()
            .downcast::<FASTADecoderV1_0>()
            .map_err(|_| {
                Error::new(
                    "htsjdk.beta.exception.HtsjdkException",
                    format!(
                        "Unable to get reference codec for {}",
                        path.getRawInputString()
                    ),
                )
            })?;
        Ok(Box::new(ReferenceSource::new(Some(
            decoder.intoReferenceSequenceFile(),
        ))))
    }
}
