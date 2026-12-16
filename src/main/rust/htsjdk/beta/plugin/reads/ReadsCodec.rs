//! Shared plugin interface for SAM, BAM, CRAM and htsget BAM codecs.
#![allow(non_snake_case)]

use super::{ReadsDecoder, ReadsDecoderOptions, ReadsEncoder, ReadsEncoderOptions};
use crate::htsjdk::beta::plugin::{HtsCodec, HtsContentType};

pub trait ReadsCodec:
    HtsCodec<
    ReadsDecoderOptions,
    ReadsEncoderOptions,
    Decoder = dyn ReadsDecoder,
    Encoder = dyn ReadsEncoder,
>
{
    /// Concrete HtsCodec implementations delegate getContentType here.
    fn readsContentType(&self) -> HtsContentType {
        HtsContentType::ALIGNED_READS
    }
}
impl<T> ReadsCodec for T where
    T: HtsCodec<
        ReadsDecoderOptions,
        ReadsEncoderOptions,
        Decoder = dyn ReadsDecoder,
        Encoder = dyn ReadsEncoder,
    >
{
}
