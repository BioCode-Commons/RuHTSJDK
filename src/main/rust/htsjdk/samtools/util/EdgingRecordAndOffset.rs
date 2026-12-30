/*
 * The MIT License
 *
 * Copyright (c) 2016 The Broad Institute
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

//! Begin and end events for an alignment block. The matching events share
//! the same read, length, reference anchor and cached Java hash.
#![allow(non_snake_case)]

use super::{super::SAMRecord, AbstractRecordAndOffset};
use std::{
    fmt,
    ops::Deref,
    sync::{
        atomic::{AtomicI32, Ordering},
        Arc,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum EdgingRecordType {
    BEGIN,
    END,
}
impl EdgingRecordType {
    pub const fn values() -> [Self; 2] {
        [Self::BEGIN, Self::END]
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::BEGIN => "BEGIN",
            Self::END => "END",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|t| t.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.samtools.util.EdgingRecordAndOffset.Type.{name}")
            })
    }
}
impl fmt::Display for EdgingRecordType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug)]
struct Block {
    base: AbstractRecordAndOffset,
    length: i32,
    reference: i32,
    hash: AtomicI32,
}
#[derive(Debug, Clone)]
pub struct EdgingRecordAndOffset {
    block: Arc<Block>,
    start: Option<Arc<Self>>,
}

impl EdgingRecordAndOffset {
    pub fn createBeginRecord(
        record: impl Into<Arc<SAMRecord>>,
        offset: i32,
        length: i32,
        ref_pos: i32,
    ) -> Result<Self, &'static str> {
        Self::newStart(record.into(), offset, length, ref_pos)
    }

    // EdgingRecordAndOffset(SAMRecord, int) initializes the inherited state.
    fn newBase(record: Arc<SAMRecord>, offset: i32) -> AbstractRecordAndOffset {
        AbstractRecordAndOffset::new(record, offset)
    }

    // StartEdgingRecordAndOffset(SAMRecord, int, int, int).
    fn newStart(
        record: Arc<SAMRecord>,
        offset: i32,
        length: i32,
        ref_pos: i32,
    ) -> Result<Self, &'static str> {
        let base = Self::newBase(record, offset);
        if length > base.getRecord().getReadLength() {
            return Err("Block length cannot be larger than whole read length");
        }
        Ok(Self {
            block: Arc::new(Block {
                base,
                length,
                reference: ref_pos,
                hash: AtomicI32::new(0),
            }),
            start: None,
        })
    }
    pub fn createEndRecord(start: &Self) -> Self {
        Self::newEnd(start)
    }

    // EndEdgingRecordAndOffset(EdgingRecordAndOffset). The immutable block
    // already carries the same record and offset, including for nested ends.
    fn newEnd(start: &Self) -> Self {
        Self {
            block: Arc::clone(&start.block),
            start: Some(Arc::new(start.clone())),
        }
    }
    pub fn getStart(&self) -> Option<&Self> {
        self.start.as_deref()
    }
    pub fn getType(&self) -> EdgingRecordType {
        if self.start.is_some() {
            EdgingRecordType::END
        } else {
            EdgingRecordType::BEGIN
        }
    }
    pub fn getLength(&self) -> i32 {
        self.block.length
    }
    pub fn getRefPos(&self) -> i32 {
        self.block.reference
    }

    fn getRelativeOffset(&self, position: i32) -> i32 {
        position
            .wrapping_sub(self.getRefPos())
            .wrapping_add(self.getOffset())
    }

    /// Java getBaseQuality(int position) validates the offset against the
    /// read's entire quality array, even outside the current block.
    #[inline]
    pub fn getBaseQualityAt(&self, position: i32) -> Result<i8, String> {
        let offset = self.getRelativeOffset(position);
        let Some(qualities) = self.getBaseQualities() else {
            return Err(self.qualityReadError());
        };
        if offset < 0 || offset as usize >= qualities.len() {
            self.validate_for(offset, qualities, "StartEdgingRecordAndOffset")?;
        }
        Ok(qualities[offset as usize] as i8)
    }

    #[cold]
    fn qualityReadError(&self) -> String {
        // A missing array can also mean lazy BAM decoding failed. Recover
        // that error before reporting a Java null-array access.
        match self.getRecord().tryGetBaseQualities() {
            Err(error) => error.to_string(),
            Ok(_) => "Cannot read the array length because \"array\" is null".into(),
        }
    }

    pub fn hashCode(&self) -> Result<i32, String> {
        let cached = self.block.hash.load(Ordering::Relaxed);
        if cached != 0 {
            return Ok(cached);
        }
        let initial = self.getRecord().hashCode().map_err(|e| e.to_string())?;
        let value = [self.getLength(), self.getOffset(), self.getRefPos()]
            .into_iter()
            .fold(initial, |h, v| h.wrapping_mul(31).wrapping_add(v));
        self.block.hash.store(value, Ordering::Relaxed);
        Ok(value)
    }
}

impl Deref for EdgingRecordAndOffset {
    type Target = AbstractRecordAndOffset;
    fn deref(&self) -> &Self::Target {
        &self.block.base
    }
}
