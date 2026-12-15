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

//! One record of an uncompressed FASTA sequence index.
#![allow(non_snake_case)]

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Clone, Debug, Eq)]
pub struct FastaSequenceIndexEntry {
    pub(super) contig: Arc<str>,
    location: i64,
    size: i64,
    bases_per_line: i32,
    bytes_per_line: i32,
    sequence_index: i32,
}

impl FastaSequenceIndexEntry {
    /// The constructor takes the byte offset before the sequence length.
    /// The corresponding columns on disk are in the opposite order.
    pub fn new(
        contig: impl Into<Arc<str>>,
        location: i64,
        size: i64,
        bases_per_line: i32,
        bytes_per_line: i32,
        sequence_index: i32,
    ) -> Self {
        Self {
            contig: contig.into(),
            location,
            size,
            bases_per_line,
            bytes_per_line,
            sequence_index,
        }
    }

    pub fn getContig(&self) -> &str {
        &self.contig
    }

    /// Upstream protected setter. Use the index's rename method for a stored entry.
    pub fn setContig(&mut self, contig: impl Into<Arc<str>>) {
        self.contig = contig.into();
    }

    /// Zero-based byte offset of the first base in the FASTA file.
    pub const fn getLocation(&self) -> i64 {
        self.location
    }

    /// Length in bases.
    pub const fn getSize(&self) -> i64 {
        self.size
    }

    pub const fn getBasesPerLine(&self) -> i32 {
        self.bases_per_line
    }

    /// Width including the line separator.
    pub const fn getBytesPerLine(&self) -> i32 {
        self.bytes_per_line
    }

    pub const fn getSequenceIndex(&self) -> i32 {
        self.sequence_index
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    /// Java String.hashCode on the contig name alone.
    pub fn hashCode(&self) -> i32 {
        self.contig.encode_utf16().fold(0i32, |h, unit| {
            h.wrapping_mul(31).wrapping_add(i32::from(unit))
        })
    }
}

impl fmt::Display for FastaSequenceIndexEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "contig {}; location {}; size {}; basesPerLine {}; bytesPerLine {}",
            self.contig, self.location, self.size, self.bases_per_line, self.bytes_per_line
        )
    }
}

impl PartialEq for FastaSequenceIndexEntry {
    /// The ordinal is assigned while parsing and does not participate in identity.
    fn eq(&self, other: &Self) -> bool {
        self.contig == other.contig
            && self.size == other.size
            && self.location == other.location
            && self.bases_per_line == other.bases_per_line
            && self.bytes_per_line == other.bytes_per_line
    }
}

impl Hash for FastaSequenceIndexEntry {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.contig.hash(state);
    }
}
