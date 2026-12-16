//! The haploid reference plugin binds a sequence dictionary to reference records.
use super::super::HtsEncoder;
use crate::htsjdk::samtools::{reference::ReferenceSequence, SAMSequenceDictionary};

pub trait HaploidReferenceEncoder: HtsEncoder<SAMSequenceDictionary, ReferenceSequence> {}

impl<T: HtsEncoder<SAMSequenceDictionary, ReferenceSequence> + ?Sized> HaploidReferenceEncoder
    for T
{
}
