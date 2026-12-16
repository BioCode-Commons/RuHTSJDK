//! CRAM 3.1 decoder with the shared version-independent stream implementation.
use crate::htsjdk::beta::codecs::reads::cram::CRAMDecoder;

pub type CRAMDecoderV3_1 = CRAMDecoder<3, 1>;
