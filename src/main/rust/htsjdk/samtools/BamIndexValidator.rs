/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Validate browseable BAM indexes by seeking to actual chunks and the
//! nonzero virtual offsets in each linear index.
#![allow(non_snake_case, non_camel_case_types)]

use super::{BAMFileSpan, Chunk, SAMRecordError, SamReader, SamReaderError as Error};
use crate::throwable::is_error;
use std::fmt;
type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum IndexValidationStringency {
    EXHAUSTIVE,
    LESS_EXHAUSTIVE,
    NONE,
}
impl IndexValidationStringency {
    pub const fn values() -> &'static [Self] {
        &[Self::EXHAUSTIVE, Self::LESS_EXHAUSTIVE, Self::NONE]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::EXHAUSTIVE => "EXHAUSTIVE",
            Self::LESS_EXHAUSTIVE => "LESS_EXHAUSTIVE",
            Self::NONE => "NONE",
        }
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub fn valueOf(name: &str) -> std::result::Result<Self, String> {
        Self::values().iter().copied().find(|v|v.name()==name).ok_or_else(||format!("No enum constant htsjdk.samtools.BamIndexValidator.IndexValidationStringency.{name}"))
    }
}
impl fmt::Display for IndexValidationStringency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub struct BamIndexValidator;
impl BamIndexValidator {
    pub fn exhaustivelyTestIndex<'a>(reader: &mut (impl SamReader<'a> + ?Sized)) -> Result<i32> {
        Self::validate(reader, false)
    }
    /// HTSJDK visits both ends even when they are the same element. The first
    /// access to an empty reference raises an index bounds error.
    pub fn lessExhaustivelyTestIndex<'a>(
        reader: &mut (impl SamReader<'a> + ?Sized),
    ) -> Result<i32> {
        Self::validate(reader, true)
    }
    fn positions(length: usize, ends: bool) -> impl Iterator<Item = usize> {
        (0..if ends { 2 } else { length }).map(move |i| {
            if ends && i == 1 {
                length.saturating_sub(1)
            } else {
                i
            }
        })
    }
    fn validate<'a>(reader: &mut (impl SamReader<'a> + ?Sized), ends: bool) -> Result<i32> {
        if !reader.indexing().hasBrowseableIndex()? {
            return Ok(0);
        }
        let linear = match reader.r#type()?.indexExtension() {
            Some("bai") => true,
            Some("csi") => false,
            _ => return Ok(0),
        };
        let index = reader.indexing().getBrowseableIndex()?;
        // A seekable CSI stream (unlike a CSI file) reports BAM_TYPE in
        // HTSJDK. Its validator then attempts the concrete BAI cast.
        if linear && index.asCSIIndex().is_some() {
            return Err(SAMRecordError::ClassCast(
                "class htsjdk.samtools.CSIIndex cannot be cast to class htsjdk.samtools.CachingBAMFileIndex (htsjdk.samtools.CSIIndex and htsjdk.samtools.CachingBAMFileIndex are in unnamed module of loader 'app')".into(),
            ).into());
        }
        let count = index.getNumberOfReferences()?;
        let mut chunk_count = 0i32;
        let mut index_count = 0i32;
        for reference in 0..count {
            let (chunks, offsets) = {
                let index = reader.indexing().getBrowseableIndex()?;
                let missing = || SAMRecordError::NullPointer("Missing BAM index content".into());
                if let Some(csi) = index.asCSIIndex() {
                    let content = csi.getQueryResults(reference)?.ok_or_else(missing)?;
                    (content.getAllChunks(), Vec::new())
                } else {
                    let content = index.getQueryResults(reference)?.ok_or_else(missing)?;
                    let offsets = if linear {
                        content.getLinearIndex().getIndexEntries().to_vec()
                    } else {
                        Vec::new()
                    };
                    (content.getAllChunks(), offsets)
                }
            };
            for i in Self::positions(chunks.len(), ends) {
                chunk_count = chunk_count.wrapping_add(1);
                let chunk = chunks.get(i).copied().ok_or_else(|| {
                    Error::Bounds(format!(
                        "Index {i} out of bounds for length {}",
                        chunks.len()
                    ))
                })?;
                let mut it = reader
                    .indexing()
                    .iteratorForSpan(&BAMFileSpan::fromChunk(chunk))?;
                let first = it.validate_next();
                it.close();
                if let Err(e) = first {
                    if is_error(e.className()) {
                        return Err(e);
                    }
                    let message = if ends {
                        format!("Exception querying chunk {i} from reference index {reference}")
                    } else {
                        format!("Exception in BamIndexValidator. Last good record null in chunk {chunk} chunkCount={chunk_count}")
                    };
                    return Err(Error::Validation(message, Box::new(e)));
                }
            }
            if !linear {
                continue;
            }
            for i in Self::positions(offsets.len(), ends) {
                if ends {
                    index_count = index_count.wrapping_add(1);
                }
                let offset = *offsets.get(i).ok_or_else(|| {
                    SAMRecordError::Index(format!(
                        "Index {i} out of bounds for length {}",
                        offsets.len()
                    ))
                })?;
                if offset == 0 {
                    continue;
                }
                let span = BAMFileSpan::fromChunk(Chunk::new(offset, offset.wrapping_add(1)));
                let result = reader.indexing().iteratorForSpan(&span).and_then(|mut it| {
                    let record = it.validate_next();
                    it.close();
                    record
                });
                if let Err(e) = result {
                    if is_error(e.className()) {
                        return Err(e);
                    }
                    return Err(Error::Validation(format!("Exception in BamIndexValidator. Linear index access failure {offset} indexCount={index_count}"),Box::new(e)));
                }
                if !ends {
                    index_count = index_count.wrapping_add(1);
                }
            }
        }
        Ok(chunk_count)
    }
}
