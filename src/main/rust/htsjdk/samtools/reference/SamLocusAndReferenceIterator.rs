/*
 * The MIT License
 *
 * Copyright (c) 2009-2018 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */

//! Pair each pileup position with the corresponding reference base. The
//! caller retains the source iterators and controls their lifetimes.
#![allow(non_snake_case)]
use super::super::{
    util::{
        IteratorError, LocusInfo, LocusIteratorError, RecordAndOffset, SamLocusIterator,
        SequenceUtil, SequenceUtilError,
    },
    SAMException,
};
use super::ReferenceSequenceFileWalker;
use std::fmt;

#[derive(Debug)]
pub enum SamLocusAndReferenceError {
    IllegalArgument(String),
    NullPointer(String),
    Index(String),
    Source(Box<LocusIteratorError>),
    Reference(SAMException),
    Dictionary(Box<SequenceUtilError>),
}
use SamLocusAndReferenceError as Failure;
type Result<T> = std::result::Result<T, Failure>;
impl Failure {
    pub fn className(&self) -> &'static str {
        match self {
            Self::IllegalArgument(_) => "java.lang.IllegalArgumentException",
            Self::NullPointer(_) => "java.lang.NullPointerException",
            Self::Index(_) => "java.lang.ArrayIndexOutOfBoundsException",
            Self::Source(e) => e.className(),
            Self::Reference(e) => e.getClassName(),
            Self::Dictionary(e) => e.className(),
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::IllegalArgument(s) | Self::NullPointer(s) | Self::Index(s) => Some(s.clone()),
            Self::Source(e) => e.getMessage(),
            Self::Reference(e) => e.getMessage().map(str::to_owned),
            Self::Dictionary(e) => Some(e.getMessage()),
        }
    }
}
impl From<LocusIteratorError> for Failure {
    fn from(e: LocusIteratorError) -> Self {
        Self::Source(Box::new(e))
    }
}
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.getMessage().as_deref().unwrap_or(self.className()))
    }
}
impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Source(e) => Some(e.as_ref()),
            Self::Reference(e) => Some(e),
            Self::Dictionary(e) => Some(e.as_ref()),
            _ => None,
        }
    }
}
#[derive(Clone, Debug)]
pub struct SAMLocusAndReference {
    locus: LocusInfo,
    base: u8,
}
impl SAMLocusAndReference {
    pub fn new(locus: LocusInfo, referenceBase: u8) -> Self {
        Self {
            locus,
            base: referenceBase,
        }
    }
    pub fn getLocus(&self) -> &LocusInfo {
        &self.locus
    }
    pub fn getReferenceBase(&self) -> u8 {
        self.base
    }
    pub fn getRecordAndOffsets(&self) -> &[RecordAndOffset] {
        self.locus.getRecordAndOffsets()
    }
}

pub struct SamLocusAndReferenceIterator<'a, 'reference, 'reader, 'input> {
    source: &'a mut ReferenceSequenceFileWalker<'reference>,
    loci: &'a mut SamLocusIterator<'reader, 'input>,
    iterated: bool,
}
impl<'a, 'reference, 'reader, 'input>
    SamLocusAndReferenceIterator<'a, 'reference, 'reader, 'input>
{
    pub const BASE_BEFORE_REFERENCE_START: u8 = b'-';
    pub fn new(
        source: &'a mut ReferenceSequenceFileWalker<'reference>,
        loci: &'a mut SamLocusIterator<'reader, 'input>,
    ) -> Result<Self> {
        let header = loci.getHeader().getSequenceDictionary();
        let dictionary = source
            .tryGetSequenceDictionary()
            .map_err(Failure::Reference)?;
        if !SequenceUtil::areSequenceDictionariesEqual(header, dictionary)
            .map_err(|e| Failure::Dictionary(Box::new(e)))?
        {
            let reference=dictionary.ok_or_else(||Failure::NullPointer("Cannot invoke \"htsjdk.samtools.SAMSequenceDictionary.toString()\" because the return value of \"htsjdk.samtools.reference.ReferenceSequenceFileWalker.getSequenceDictionary()\" is null".to_owned()))?;
            let first = header
                .toString()
                .map_err(|s| Failure::IllegalArgument(s.to_owned()))?;
            let second = reference
                .toString()
                .map_err(|s| Failure::IllegalArgument(s.to_owned()))?;
            return Err(Failure::IllegalArgument(format!(
                "reference and locus iterator have difference dictionaries.{first}{second}"
            )));
        }
        Ok(Self {
            source,
            loci,
            iterated: false,
        })
    }
    pub fn iterator(&mut self) -> std::result::Result<&mut Self, IteratorError> {
        if self.iterated {
            return Err(IteratorError::IllegalStateException(
                "May not call iterator() more than once on IterableOnceIterator.",
            ));
        }
        self.iterated = true;
        Ok(self)
    }
    pub fn hasNext(&mut self) -> Result<bool> {
        Ok(self.loci.hasNext()?)
    }
    pub fn nextLocus(&mut self) -> Result<Option<SAMLocusAndReference>> {
        let Some(locus) = self.loci.nextLocus()? else {
            return Ok(None);
        };
        let sequence = self
            .source
            .getWithNameAndLength(
                locus.getSequenceIndex(),
                locus.getSequenceName().unwrap_or("null"),
                locus.getSequenceLength(),
            )
            .map_err(Failure::Reference)?;
        let position = locus.getPosition();
        let base = if position == 0 {
            Self::BASE_BEFORE_REFERENCE_START
        } else {
            let n = position.wrapping_sub(1);
            *sequence.getBases().get(n as usize).ok_or_else(|| {
                Failure::Index(format!(
                    "Index {n} out of bounds for length {}",
                    sequence.length()
                ))
            })?
        };
        Ok(Some(SAMLocusAndReference::new(locus, base)))
    }
    pub fn remove(&mut self) -> std::result::Result<(), IteratorError> {
        Err(IteratorError::UnsupportedOperationException(Some(
            "remove() not supported",
        )))
    }
    /// IterableOnceIterator.close does not close either supplied input.
    pub fn close(&mut self) {}
}
impl Iterator for SamLocusAndReferenceIterator<'_, '_, '_, '_> {
    type Item = Result<SAMLocusAndReference>;
    fn next(&mut self) -> Option<Self::Item> {
        self.nextLocus().transpose()
    }
}
