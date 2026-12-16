//! CRAM 3.1 encoder with the shared version-independent stream implementation.
use crate::htsjdk::beta::codecs::reads::cram::CRAMEncoder;

pub type CRAMEncoderV3_1 = CRAMEncoder<3, 1>;
