/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! External sorting of primitive signed 64-bit values.
//!
//! The primitive API has a separate transition into iteration. Every spill
//! stores signed longs in the DataOutputStream big-endian representation.
#![allow(non_snake_case)]

use super::{
    sorting_collection::{Merge, Spill, SpillFormat},
    SortingCollectionCodec, SortingError,
};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone)]
struct LongCodec;
impl SortingCollectionCodec<i64> for LongCodec {
    fn encode(&mut self, value: &i64, stream: &mut dyn Write) -> io::Result<()> {
        stream.write_all(&value.to_be_bytes())
    }
    fn decode(&mut self, stream: &mut dyn Read) -> io::Result<Option<i64>> {
        let mut data = [0; 8];
        match stream.read_exact(&mut data) {
            Ok(()) => Ok(Some(i64::from_be_bytes(data))),
            // HTSJDK's FileValueIterator treats any EOFException as exhaustion.
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn compare(left: &i64, right: &i64) -> i32 {
    left.cmp(right) as i32
}

pub struct SortingLongCollection {
    directories: Vec<PathBuf>,
    limit: usize,
    values: Vec<i64>,
    index: usize,
    done: bool,
    cleaned: bool,
    merge: Option<Merge<i64, LongCodec>>,
    files: Vec<Spill>,
}

impl SortingLongCollection {
    pub const SIZEOF: i32 = 8;
    pub const MAX_ITEMS_IN_RAM: i32 = ((i32::MAX / Self::SIZEOF) as i64 * 999 / 1000) as i32;

    pub fn new<P: AsRef<Path>>(
        max_values_in_ram: i32,
        directories: impl IntoIterator<Item = P>,
    ) -> Result<Self, SortingError> {
        if max_values_in_ram <= 0 {
            return Err(SortingError::IllegalArgumentException(
                "maxValuesInRam must be > 0",
            ));
        }
        Ok(Self {
            directories: directories
                .into_iter()
                .map(|d| d.as_ref().to_owned())
                .collect(),
            limit: max_values_in_ram.min(Self::MAX_ITEMS_IN_RAM) as usize,
            values: Vec::new(),
            index: 0,
            done: false,
            cleaned: false,
            merge: None,
            files: Vec::new(),
        })
    }

    pub fn add(&mut self, value: i64) -> Result<(), SortingError> {
        if self.done {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot add after calling doneAddingStartIteration()",
            )));
        }
        if self.values.len() == self.limit {
            self.spillToDisk()?;
        }
        self.values.push(value);
        Ok(())
    }
    fn spillToDisk(&mut self) -> Result<(), SortingError> {
        self.values.sort_unstable();
        self.files.push(Spill::write(
            &self.directories,
            &self.values,
            &mut LongCodec,
            SpillFormat::PlainLongs,
        )?);
        self.values.clear();
        Ok(())
    }

    pub fn doneAddingStartIteration(&mut self) -> Result<(), SortingError> {
        if self.done || self.cleaned {
            return Err(SortingError::IllegalStateException(Some(
                "Cannot call doneAddingStartIteration() after cleanup() was called.",
            )));
        }
        // HTSJDK ends the add phase before either the last spill or the
        // merge can fail. A failed final spill leaves the sorted tail in RAM.
        self.done = true;
        if self.files.is_empty() {
            self.values.sort_unstable();
        } else {
            if !self.values.is_empty() {
                self.spillToDisk()?;
            }
            self.values = Vec::new();
            self.merge = Some(Merge::open(&self.files, &LongCodec, &compare)?);
        }
        Ok(())
    }

    pub fn hasNext(&self) -> Result<bool, SortingError> {
        if !self.done || self.cleaned {
            return Err(SortingError::IllegalStateException(None));
        }
        Ok(match &self.merge {
            Some(merge) => merge.hasNext(),
            None => self.index < self.values.len(),
        })
    }

    /// HTSJDK's primitive collection has a throwing next method and no
    /// Iterator implementation.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<i64, SortingError> {
        if !self.hasNext()? {
            return Err(SortingError::NoSuchElementException);
        }
        if let Some(merge) = &mut self.merge {
            return merge.pop(&compare);
        }
        let value = self.values[self.index];
        self.index += 1;
        Ok(value)
    }
    pub fn cleanup(&mut self) {
        self.done = true;
        self.cleaned = true;
        self.merge = None;
        self.files.clear();
        self.values = Vec::new();
    }
}
