//! FASTA v1.0 signature recognition and decoder construction.
#![allow(non_snake_case, non_camel_case_types)]

use super::FASTADecoderV1_0;
use crate::htsjdk::{
    beta::{
        io::bundle::{Bundle, BundleResourceError as Error, SignatureStream},
        plugin::{
            hapref::{
                HaploidReferenceDecoder, HaploidReferenceDecoderOptions, HaploidReferenceEncoder,
                HaploidReferenceEncoderOptions, HaploidReferenceFormats,
            },
            HtsCodec, HtsContentType, HtsVersion, Upgradeable,
        },
    },
    io::IOPath,
    samtools::util::{BlockCompressedStreamConstants, FileExtensions, IOUtil},
};
use flate2::bufread::MultiGzDecoder;
use std::io::Read;

#[derive(Clone, Copy, Debug, Default)]
pub struct FASTACodecV1_0;

impl FASTACodecV1_0 {
    pub const VERSION_1: HtsVersion = HtsVersion::new(1, 0, 0);
    pub const fn new() -> Self {
        Self
    }

    fn unsupported(message: &str) -> Error {
        Error::new(
            "htsjdk.beta.exception.HtsjdkUnsupportedOperationException",
            message,
        )
    }

    // A failed gzip probe falls back to the first raw byte. A valid but empty
    // gzip member is EOF. Match the 512-byte read-ahead of GZIPInputStream
    // following its variable-length header for ordinary gzip and BGZF prefixes.
    fn first_byte(stream: &mut SignatureStream) -> i32 {
        stream.mark(IOUtil::GZIP_HEADER_READ_LENGTH);
        let mut byte = [0u8; 1];
        let (remaining, result) = {
            let mut decoder = MultiGzDecoder::new(&mut *stream);
            (decoder.get_ref().available(), decoder.read(&mut byte))
        };
        match result {
            Err(_) => {
                stream.reset();
                stream.readByte()
            }
            Ok(count) => {
                let consumed = remaining.saturating_sub(stream.available());
                let extra = (512 - consumed % 512) % 512;
                SignatureStream::skip(stream, extra as i64);
                if count == 0 {
                    -1
                } else {
                    i32::from(byte[0])
                }
            }
        }
    }
}

impl HtsCodec<HaploidReferenceDecoderOptions, HaploidReferenceEncoderOptions> for FASTACodecV1_0 {
    type Decoder = dyn HaploidReferenceDecoder;
    type Encoder = dyn HaploidReferenceEncoder;

    fn getContentType(&self) -> HtsContentType {
        HtsContentType::HAPLOID_REFERENCE
    }
    fn getVersion(&self) -> HtsVersion {
        Self::VERSION_1
    }
    fn getFileFormat(&self) -> &str {
        HaploidReferenceFormats::FASTA
    }
    fn className(&self) -> &'static str {
        "htsjdk.beta.codecs.hapref.fasta.FASTACodecV1_0"
    }

    fn getSignatureLength(&self) -> i32 {
        BlockCompressedStreamConstants::MAX_COMPRESSED_BLOCK_SIZE as i32
    }
    fn canDecodeSignature(
        &self,
        stream: &mut SignatureStream,
        source: &str,
    ) -> Result<bool, Error> {
        let ch = Self::first_byte(stream);
        if ch == -1 {
            return Err(Error::new(
                "htsjdk.beta.exception.HtsjdkIOException",
                format!(
                    "Codec {} failed probing signature for resource {source}",
                    self.getDisplayName()
                ),
            ));
        }
        Ok(ch == i32::from(b'>'))
    }
    fn canDecodeURI(&self, path: &dyn IOPath) -> Result<bool, Error> {
        for extension in FileExtensions::FASTA {
            if path.hasExtension(extension)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn getDecoder(
        &self,
        bundle: &Bundle,
        _: &HaploidReferenceDecoderOptions,
    ) -> Result<Box<Self::Decoder>, Error> {
        Ok(Box::new(FASTADecoderV1_0::new(bundle)?))
    }
    fn getEncoder(
        &self,
        _: &Bundle,
        _: &HaploidReferenceEncoderOptions,
    ) -> Result<Box<Self::Encoder>, Error> {
        Err(Self::unsupported("FASTA encoder not implemented"))
    }
    fn tryRunVersionUpgrade(&mut self, _: &HtsVersion, _: &HtsVersion) -> Result<bool, Error> {
        Err(Self::unsupported("Not implemented"))
    }
}

impl Upgradeable for FASTACodecV1_0 {
    /// The boolean interface cannot carry exceptions. Use tryRunVersionUpgrade
    /// to obtain the original unsupported-operation error.
    fn runVersionUpgrade(&mut self, _: &HtsVersion, _: &HtsVersion) -> bool {
        false
    }
}
