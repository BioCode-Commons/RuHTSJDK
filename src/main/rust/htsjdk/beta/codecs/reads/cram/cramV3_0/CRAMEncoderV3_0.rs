//! CRAM 3.0 encoder with the shared version-independent stream implementation.
use crate::htsjdk::beta::codecs::reads::cram::CRAMEncoder;

pub type CRAMEncoderV3_0 = CRAMEncoder<3, 0>;
