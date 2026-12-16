//! VCF record order by dictionary position and then genomic start.
//! Records need only implement Locatable. Equal starts compare equal even
//! when an allele, end coordinate, or ID differs.
#![allow(non_snake_case)]
use crate::htsjdk::{
    samtools::{util::Locatable, SAMSequenceDictionary},
    variant::vcf::{VCFContigHeaderLine, VCFHeaderLineError as Error},
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct VariantContextComparator {
    indices: HashMap<String, i32>,
    unnamed: Option<i32>,
}
impl VariantContextComparator {
    pub fn getSequenceNameList(dictionary: &SAMSequenceDictionary) -> Vec<Option<&str>> {
        dictionary
            .getSequences()
            .iter()
            .map(|r| r.getSequenceName())
            .collect()
    }
    pub fn new(contigs: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Self, Error> {
        Self::fromOptional(
            contigs
                .into_iter()
                .map(|name| Some(name.as_ref().to_owned())),
        )
    }
    pub fn fromOptional(contigs: impl IntoIterator<Item = Option<String>>) -> Result<Self, Error> {
        let mut indices = HashMap::new();
        let mut unnamed = None;
        for (i, name) in contigs.into_iter().enumerate() {
            let prev = match name {
                Some(name) => indices.insert(name, i as i32),
                None => unnamed.replace(i as i32),
            };
            if prev.is_some() {
                return Err(Error::IllegalArgument(
                    "There are duplicate contigs/chromosomes in the input contig list.".into(),
                ));
            }
        }
        if indices.is_empty() && unnamed.is_none() {
            return Err(Error::IllegalArgument(
                "One or more contigs must be in the contig list.".into(),
            ));
        }
        Ok(Self { indices, unnamed })
    }
    pub fn fromDictionary(dictionary: &SAMSequenceDictionary) -> Result<Self, Error> {
        Self::fromOptional(
            Self::getSequenceNameList(dictionary)
                .into_iter()
                .map(|s| s.map(str::to_owned)),
        )
    }
    pub fn fromHeaderLines<'a>(
        headerLines: impl IntoIterator<Item = &'a VCFContigHeaderLine>,
    ) -> Result<Self, Error> {
        let mut indices = HashMap::new();
        for line in headerLines {
            if indices
                .insert(line.getID().to_owned(), line.getContigIndex())
                .is_some()
            {
                return Err(Error::IllegalArgument(
                    "There are duplicate contigs/chromosomes in the input header line collection."
                        .into(),
                ));
            }
        }
        if indices.is_empty() {
            return Err(Error::IllegalArgument(
                "One or more header lines must be in the header line collection.".into(),
            ));
        }
        if indices.values().collect::<HashSet<_>>().len() != indices.len() {
            return Err(Error::IllegalArgument(
                "One or more contigs share the same index number.".into(),
            ));
        }
        Ok(Self {
            indices,
            unnamed: None,
        })
    }
    fn index(&self, record: &dyn Locatable) -> Result<i32, Error> {
        match record.getContig(){
            Some(name)=>self.indices.get(name).copied(),
            None=>self.unnamed,
        }.ok_or_else(||Error::NullPointer("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"java.util.Map.get(Object)\" is null".into()))
    }
    pub fn compare(&self, first: &dyn Locatable, second: &dyn Locatable) -> Result<i32, Error> {
        let diff = self.index(first)?.wrapping_sub(self.index(second)?);
        Ok(if diff != 0 {
            diff
        } else {
            first.getStart().wrapping_sub(second.getStart())
        })
    }
    pub fn isCompatible<'a>(
        &self,
        headerLines: impl IntoIterator<Item = &'a VCFContigHeaderLine>,
    ) -> bool {
        headerLines
            .into_iter()
            .all(|h| self.indices.get(h.getID()) == Some(&h.getContigIndex()))
    }
}
