//! CRAM 2.1 encoder with the shared version-independent stream implementation.
use crate::htsjdk::beta::codecs::reads::cram::CRAMEncoder;

pub type CRAMEncoderV2_1 = CRAMEncoder<2, 1>;
