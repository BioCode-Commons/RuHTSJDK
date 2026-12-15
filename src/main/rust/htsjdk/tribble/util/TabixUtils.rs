/*
 * The MIT License
 *
 * Copyright (c) 2013 The Broad Institute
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

//! Public Tabix data holders, unsigned virtual offsets, and TBI dictionary extraction.
#![allow(non_snake_case)]

use crate::htsjdk::{
    samtools::{
        util::{decode_utf8, BlockCompressedInputStream, FileExtensions},
        SAMSequenceDictionary, SAMSequenceRecord,
    },
    tribble::{readers::TabixReader, TribbleException},
};
use std::{
    collections::HashMap,
    io::{self, Read},
    path::Path,
};

/// A chunk's starting and ending virtual offsets. Java compares only the
/// starting offset, interpreting the signed long's bits as unsigned.
#[derive(Clone, Copy, Debug)]
pub struct TPair64 {
    pub u: i64,
    pub v: i64,
}

impl TPair64 {
    pub const fn new(u: i64, v: i64) -> Self {
        Self { u, v }
    }
    pub fn compareTo(&self, other: &Self) -> i32 {
        (self.u as u64).cmp(&(other.u as u64)) as i32
    }
}

/// Java's default constructor leaves both public arrays uninitialized.
#[derive(Clone, Debug, Default)]
pub struct TIndex {
    pub b: Option<HashMap<i32, Vec<TPair64>>>,
    pub l: Option<Vec<i64>>,
}
impl TIndex {
    pub const fn new() -> Self {
        Self { b: None, l: None }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TIntv {
    pub tid: i32,
    pub beg: i32,
    pub end: i32,
}
impl TIntv {
    pub const fn new() -> Self {
        Self {
            tid: 0,
            beg: 0,
            end: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TabixUtils;

impl TabixUtils {
    pub const STANDARD_INDEX_EXTENSION: &'static str = FileExtensions::TABIX_INDEX;
    pub const fn new() -> Self {
        Self
    }

    pub const fn less64(u: i64, v: i64) -> bool {
        (u as u64) < (v as u64)
    }

    /// The index stores names without sequence lengths. HTSJDK uses each
    /// name's encoded byte count as the corresponding SAM sequence length.
    pub fn getSequenceDictionary(
        tabix_index: impl AsRef<Path>,
    ) -> Result<SAMSequenceDictionary, TribbleException> {
        fn read(path: &Path) -> io::Result<SAMSequenceDictionary> {
            let mut input = BlockCompressedInputStream::fromFile(path)?;
            input.readBuffer(&mut [0; 32])?;
            let mut sequences = Vec::new();
            for (name, len) in TabixUtils::read_names(&mut input)? {
                sequences.push(SAMSequenceRecord::new(&name, len).map_err(io::Error::other)?);
            }
            input.close()?;
            SAMSequenceDictionary::fromSequences(sequences).map_err(io::Error::other)
        }

        read(tabix_index.as_ref())
            .map_err(|err| TribbleException::new(format!("Unable to read tabix index: {err}")))
    }

    pub(crate) fn read_names(
        input: &mut BlockCompressedInputStream<'_>,
    ) -> io::Result<Vec<(String, i32)>> {
        let length = TabixReader::readInt(input)?;
        if length < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                length.to_string(),
            ));
        }
        // Grow only for bytes actually present in the compressed input.
        let mut bytes = Vec::new();
        input.take(length as u64).read_to_end(&mut bytes)?;
        if bytes.len() != length as usize {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Truncated Tabix sequence dictionary",
            ));
        }
        let mut names = Vec::new();
        for field in bytes.split_inclusive(|&b| b == 0) {
            if let Some(name) = field.strip_suffix(&[0]) {
                names.push((decode_utf8(name.to_vec()), name.len() as i32));
            }
        }
        Ok(names)
    }
}
