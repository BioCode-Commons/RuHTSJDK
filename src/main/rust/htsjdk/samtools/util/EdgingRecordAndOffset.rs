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

use super::{
    super::{SAMRecord, SAMRecordError as Error},
    AbstractRecordAndOffset,
};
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
        let record = record.into();
        if length > record.getReadLength() {
            return Err("Block length cannot be larger than whole read length");
        }
        Ok(Self {
            block: Arc::new(Block {
                base: AbstractRecordAndOffset::new(record, offset),
                length,
                reference: ref_pos,
                hash: AtomicI32::new(0),
            }),
            start: None,
        })
    }
    pub fn createEndRecord(start: &Self) -> Self {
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

    /// Java getBaseQuality(int position) validates the offset against the
    /// read's entire quality array, even outside the current block.
    pub fn getBaseQualityAt(&self, position: i32) -> Result<i8, Error> {
        let offset = position
            .wrapping_sub(self.getRefPos())
            .wrapping_add(self.getOffset());
        let qualities = self.getBaseQualities()?.ok_or_else(|| {
            Error::NullPointer("Cannot read the array length because \"array\" is null".into())
        })?;
        self.validate_for(offset, qualities, "StartEdgingRecordAndOffset")?;
        Ok(qualities[offset as usize] as i8)
    }

    pub fn hashCode(&self) -> Result<i32, Error> {
        let cached = self.block.hash.load(Ordering::Relaxed);
        if cached != 0 {
            return Ok(cached);
        }
        let initial = self.getRecord().hashCode()?;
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
