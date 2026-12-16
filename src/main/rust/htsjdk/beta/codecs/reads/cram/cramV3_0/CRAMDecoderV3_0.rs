//! CRAM 3.0 decoder with the shared version-independent stream implementation.
use crate::htsjdk::beta::codecs::reads::cram::CRAMDecoder;

pub type CRAMDecoderV3_0 = CRAMDecoder<3, 0>;
