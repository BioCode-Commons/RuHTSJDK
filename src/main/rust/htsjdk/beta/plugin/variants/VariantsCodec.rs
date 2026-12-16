//! Variant plugin type family.
#![allow(non_snake_case)]
use super::{
    super::{HtsCodec, HtsContentType},
    VariantsDecoder, VariantsDecoderOptions, VariantsEncoder, VariantsEncoderOptions,
};

pub trait VariantsCodec:
    HtsCodec<
    VariantsDecoderOptions,
    VariantsEncoderOptions,
    Decoder = dyn VariantsDecoder,
    Encoder = dyn VariantsEncoder,
>
{
    fn variantsContentType() -> HtsContentType
    where
        Self: Sized,
    {
        HtsContentType::VARIANT_CONTEXTS
    }
}
impl<T> VariantsCodec for T where
    T: HtsCodec<
        VariantsDecoderOptions,
        VariantsEncoderOptions,
        Decoder = dyn VariantsDecoder,
        Encoder = dyn VariantsEncoder,
    >
{
}
