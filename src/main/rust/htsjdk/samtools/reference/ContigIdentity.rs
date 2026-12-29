/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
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
//! Where the bases of a contig come from. There is no counterpart in HTSJDK.
#![allow(non_snake_case)]

use super::super::util::GZIIndex;
use super::FastaSequenceIndexEntry;
use std::{fs::Metadata, sync::Arc};

/// An open file as the system describes it. After a change of the file it is another one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileIdentity {
    device: u64,
    inode: u64,
    size: u64,
    /// Seconds and nanoseconds of the last change of the data, and of the file at all.
    modified: (i64, i64),
    changed: (i64, i64),
    /// Where the blocks begin, for a compressed file.
    blocks: Option<Arc<GZIIndex>>,
}

impl FileIdentity {
    // Equivalence: EQH-CRAM-CONTIGS
    /// None if the system tells too little, or if it is no regular file.
    #[cfg(unix)]
    pub(super) fn new(file: &Metadata, blocks: Option<&Arc<GZIIndex>>) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        file.is_file().then(|| Self {
            device: file.dev(),
            inode: file.ino(),
            size: file.size(),
            modified: (file.mtime(), file.mtime_nsec()),
            changed: (file.ctime(), file.ctime_nsec()),
            blocks: blocks.cloned(),
        })
    }
    #[cfg(not(unix))]
    pub(super) fn new(_: &Metadata, _: Option<&Arc<GZIIndex>>) -> Option<Self> {
        None
    }
}

/// A smaller contig is read again each time, as one piece. To remember it, and to ask the system
/// whether the file is still the same, takes about as long. The tests share most contigs.
pub(crate) const SMALL_CONTIG: usize = if cfg!(test) { 10 } else { 1 << 17 };

/// The columns of the FASTA index that say where the bases are.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ContigPlace {
    location: i64,
    size: i64,
    bases_per_line: i32,
    bytes_per_line: i32,
}

// Equivalence: EQH-CRAM-CONTIGS
/// Two readers that give the same identity read the same bases.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContigIdentity {
    pub(crate) file: FileIdentity,
    pub(crate) place: ContigPlace,
}

impl ContigIdentity {
    pub(super) fn new(file: FileIdentity, entry: &FastaSequenceIndexEntry) -> Self {
        let place = ContigPlace {
            location: entry.getLocation(),
            size: entry.getSize(),
            bases_per_line: entry.getBasesPerLine(),
            bytes_per_line: entry.getBytesPerLine(),
        };
        Self { file, place }
    }
    pub(crate) const fn length(&self) -> i64 {
        self.place.size
    }
}

impl ContigIdentity {
    // Equivalence: EQH-CRAM-PIECES
    /// Only these layouts have the same translation at every buffer boundary.
    pub(crate) fn can_slice(&self) -> bool {
        let p = self.place;
        p.location >= 0
            && (1..=i64::from(i32::MAX - 2)).contains(&p.size)
            && p.bases_per_line > 0
            && matches!(p.bytes_per_line.checked_sub(p.bases_per_line), Some(0 | 1))
            && p.location.checked_add(2 * p.size).is_some()
    }

    // Equivalence: EQH-CRAM-PIECES
    /// For compressed data, restart at exactly the seeks made by the whole query.
    /// A wrong block index may map an intermediate seek to unrelated bytes.
    pub(crate) fn transfers(&self) -> Vec<usize> {
        if self.file.blocks.is_none() {
            return Vec::new();
        }
        let bases = self.place.bases_per_line as i64;
        let width = self.place.bytes_per_line as i64;
        let capacity = i64::from(super::super::Defaults::NON_ZERO_BUFFER_SIZE);
        let mut starts = vec![0];
        let mut offset = 0;
        loop {
            offset += capacity;
            if offset % width == bases {
                offset += 1;
            }
            let next = offset / width * bases + offset % width;
            if next >= self.length() {
                break;
            }
            starts.push(next as usize);
        }
        starts
    }
}
