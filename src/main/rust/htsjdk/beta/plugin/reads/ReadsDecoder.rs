//! A read decoder supplies both interval queries and read-specific lookups.

use super::ReadsQuery;
use crate::htsjdk::{
    beta::{io::bundle::BundleResourceError, plugin::HtsDecoder},
    samtools::{SAMFileHeader, SAMRecord},
};

pub trait ReadsDecoder:
    HtsDecoder<SAMFileHeader, SAMRecord> + ReadsQuery<SAMRecord, Error = BundleResourceError>
{
}
impl<T> ReadsDecoder for T where
    T: HtsDecoder<SAMFileHeader, SAMRecord> + ReadsQuery<SAMRecord, Error = BundleResourceError>
{
}
