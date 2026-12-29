/*
 * The MIT License
 *
 * Copyright (c) 2009-2016 The Broad Institute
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

//! Forward-only reference traversal with a single cached sequence.
//! Borrow an open source or open a local FASTA file for sequential traversal.
#![allow(non_snake_case)]

use super::super::{SAMException, SAMSequenceDictionary};
use super::{ReferenceSequence, ReferenceSequenceFile};
use std::{
    io,
    ops::{Deref, DerefMut},
    path::Path,
    sync::Arc,
};

enum Source<'a> {
    Borrowed(&'a mut dyn ReferenceSequenceFile),
    Owned(Box<dyn ReferenceSequenceFile + 'a>),
}
impl<'a> Deref for Source<'a> {
    type Target = dyn ReferenceSequenceFile + 'a;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(source) => &**source,
            Self::Owned(source) => source.as_ref(),
        }
    }
}
impl DerefMut for Source<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Borrowed(source) => &mut **source,
            Self::Owned(source) => source.as_mut(),
        }
    }
}
impl ReferenceSequenceFileWalker<'static> {
    pub fn fromPath(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        let source = super::ReferenceSequenceFileFactory::getReferenceSequenceFileWithOptions(
            path, true, false,
        )?;
        Ok(Self {
            source: Source::Owned(source),
            current: None,
        })
    }
    pub fn fromFile(path: impl AsRef<Path>) -> Result<Self, SAMException> {
        Self::fromPath(path)
    }
}

pub struct ReferenceSequenceFileWalker<'a> {
    source: Source<'a>,
    current: Option<Arc<ReferenceSequence>>,
}

impl<'a> ReferenceSequenceFileWalker<'a> {
    pub fn new(source: &'a mut dyn ReferenceSequenceFile) -> Self {
        Self {
            source: Source::Borrowed(source),
            current: None,
        }
    }
    pub fn getWithNameAndLength(
        &mut self,
        index: i32,
        name: &str,
        length: i32,
    ) -> Result<&ReferenceSequence, SAMException> {
        let sequence = self.get(index)?;
        if sequence.getName() != name {
            return Err(SAMException::withMessage(format!(
                "Sequence name mismatch at sequence index ({}, {}) != {name}",
                sequence.getContigIndex(),
                sequence.getName()
            )));
        }
        if sequence.length() != length {
            return Err(SAMException::withMessage(format!(
                "Sequence length mismatch for ({index}, {name}).  expected {length} but found {}",
                sequence.length()
            )));
        }
        Ok(sequence)
    }
    pub fn get(&mut self, index: i32) -> Result<&ReferenceSequence, SAMException> {
        if let Some(sequence) = &self.current {
            if sequence.getContigIndex() > index {
                return Err(SAMException::withMessage(format!(
                    "Requesting earlier reference sequence: {index} < {}",
                    sequence.getContigIndex()
                )));
            }
        }
        if self
            .current
            .as_ref()
            .is_none_or(|sequence| sequence.getContigIndex() != index)
        {
            self.current = None;
            if self.source.isIndexed() && self.source.getSequenceDictionary()?.is_some() {
                let name = self
                    .source
                    .getSequenceDictionary()?
                    .and_then(|dictionary| dictionary.getSequenceByIndex(index))
                    .and_then(|record| record.getSequenceName())
                    .map(str::to_owned);
                if let Some(name) = name {
                    self.current = self.source.getSequence(&name)?.map(Arc::new);
                }
            } else {
                loop {
                    self.current = self.source.nextSequence()?.map(Arc::new);
                    if self
                        .current
                        .as_ref()
                        .is_none_or(|sequence| sequence.getContigIndex() >= index)
                    {
                        break;
                    }
                }
            }
        }
        self.current
            .as_deref()
            .filter(|sequence| sequence.getContigIndex() == index)
            .ok_or_else(|| {
                SAMException::withMessage(format!(
                    "Reference sequence ({index}) not found in {}",
                    self.source.toString()
                ))
            })
    }
    // Equivalence: EQH-BAM-METRIC-BATCH
    /// Retain a read-only view for a batch without copying an entire chromosome.
    pub fn shared(&mut self, index: i32) -> Result<Arc<ReferenceSequence>, SAMException> {
        self.get(index)?;
        Ok(self.current.as_ref().expect("found by get").clone())
    }
    /// `get` for a caller that keeps the sequence. The walker has no current sequence then, so
    /// it must not be asked for this index or an earlier one again: HTSJDK, which has no such
    /// method, would return the current sequence or refuse the earlier one. Here an unindexed
    /// file would be read on, and an indexed one would return the earlier sequence.
    pub fn takeSequence(&mut self, index: i32) -> Result<ReferenceSequence, SAMException> {
        self.get(index)?;
        Ok(
            Arc::try_unwrap(self.current.take().expect("found by get")).unwrap_or_else(|s| {
                ReferenceSequence::new(s.getName(), s.getContigIndex(), s.getBases())
            }),
        )
    }
    // Equivalence: EQH-VALIDATION-BATCHES
    pub(in crate::htsjdk::samtools) fn cached(&self) -> Option<&Arc<ReferenceSequence>> {
        self.current.as_ref()
    }
    pub fn getSequenceDictionary(&self) -> Result<Option<&SAMSequenceDictionary>, SAMException> {
        self.source.getSequenceDictionary()
    }
    pub fn close(&mut self) -> io::Result<()> {
        self.source.close()
    }
}
