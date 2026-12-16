//! Codec interface for haploid reference records and their sequence dictionary.
use super::{
    super::HtsCodec, HaploidReferenceDecoder, HaploidReferenceDecoderOptions,
    HaploidReferenceEncoder, HaploidReferenceEncoderOptions,
};

pub trait HaploidReferenceCodec:
    HtsCodec<
    HaploidReferenceDecoderOptions,
    HaploidReferenceEncoderOptions,
    Decoder = dyn HaploidReferenceDecoder,
    Encoder = dyn HaploidReferenceEncoder,
>
{
}

impl<
        T: HtsCodec<
                HaploidReferenceDecoderOptions,
                HaploidReferenceEncoderOptions,
                Decoder = dyn HaploidReferenceDecoder,
                Encoder = dyn HaploidReferenceEncoder,
            > + ?Sized,
    > HaploidReferenceCodec for T
{
}
