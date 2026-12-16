//! Header and record types accepted by a read encoder.

use crate::htsjdk::{
    beta::plugin::HtsEncoder,
    samtools::{SAMFileHeader, SAMRecord},
};

pub trait ReadsEncoder: HtsEncoder<SAMFileHeader, SAMRecord> {}
impl<T: HtsEncoder<SAMFileHeader, SAMRecord>> ReadsEncoder for T {}
