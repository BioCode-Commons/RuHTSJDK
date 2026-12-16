//! The haploid reference plugin binds a sequence dictionary to reference records.
#![allow(non_snake_case)]
use super::super::HtsDecoder;
use crate::htsjdk::samtools::{reference::ReferenceSequence, SAMSequenceDictionary};
use std::any::Any;

pub trait HaploidReferenceDecoder: HtsDecoder<SAMSequenceDictionary, ReferenceSequence> {
    /// Allow consumers that require a specific reference implementation, such as
    /// the CRAM codec, to check its concrete type and take ownership safely.
    fn intoAny(self: Box<Self>) -> Box<dyn Any>;
}

impl<T: HtsDecoder<SAMSequenceDictionary, ReferenceSequence> + 'static> HaploidReferenceDecoder
    for T
{
    fn intoAny(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}
