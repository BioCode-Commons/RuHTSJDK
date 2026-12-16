//! CRAM 2.1 decoder with the shared version-independent stream implementation.
use crate::htsjdk::beta::codecs::reads::cram::CRAMDecoder;

pub type CRAMDecoderV2_1 = CRAMDecoder<2, 1>;
