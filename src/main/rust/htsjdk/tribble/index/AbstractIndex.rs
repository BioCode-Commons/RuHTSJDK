/*
 * Copyright (c) 2007-2010 by The Broad Institute, Inc. and the Massachusetts Institute of Technology.
 * All Rights Reserved.
 *
 * This software is licensed under the terms of the GNU Lesser General Public License (LGPL), Version 2.1 which
 * is available at http://www.opensource.org/licenses/lgpl-2.1.php.
 *
 * THE SOFTWARE IS PROVIDED "AS IS." THE BROAD AND MIT MAKE NO REPRESENTATIONS OR WARRANTIES OF
 * ANY KIND CONCERNING THE SOFTWARE, EXPRESS OR IMPLIED, INCLUDING, WITHOUT LIMITATION, WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE, NONINFRINGEMENT, OR THE ABSENCE OF LATENT
 * OR OTHER DEFECTS, WHETHER OR NOT DISCOVERABLE.  IN NO EVENT SHALL THE BROAD OR MIT, OR THEIR
 * RESPECTIVE TRUSTEES, DIRECTORS, OFFICERS, EMPLOYEES, AND AFFILIATES BE LIABLE FOR ANY DAMAGES OF
 * ANY KIND, INCLUDING, WITHOUT LIMITATION, INCIDENTAL OR CONSEQUENTIAL DAMAGES, ECONOMIC
 * DAMAGES OR INJURY TO PROPERTY AND LOST PROFITS, REGARDLESS OF WHETHER THE BROAD OR MIT SHALL
 * BE ADVISED, SHALL HAVE OTHER REASON TO KNOW, OR IN FACT SHALL KNOW OF THE POSSIBILITY OF THE
 * FOREGOING.
 */

//! Shared Tribble index header, contig order and local file metadata.
//! A concrete ChrIndex type supplies the chromosome codec in place of
//! reflective Java construction.
#![allow(non_snake_case)]

use super::{Block, ChrIndex, Index, MutableIndex, TribbleIndexCreator};
use crate::htsjdk::{
    samtools::util::{absolute_path, file_uri, RuntimeIOException},
    tribble::{
        util::{local_path, LittleEndianInputStream, LittleEndianOutputStream},
        Tribble, TribbleException,
    },
};
use std::{
    collections::HashMap,
    fmt, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IndexType {
    LINEAR,
    INTERVAL_TREE,
}
impl IndexType {
    pub const fn fileHeaderTypeIdentifier(self) -> i32 {
        self.ordinal() + 1
    }
    pub const fn ordinal(self) -> i32 {
        self as i32
    }
    pub const fn values() -> [Self; 2] {
        [Self::LINEAR, Self::INTERVAL_TREE]
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::LINEAR => "LINEAR",
            Self::INTERVAL_TREE => "INTERVAL_TREE",
        }
    }
    pub fn valueOf(name: &str) -> Result<Self, String> {
        Self::values()
            .into_iter()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| {
                format!("No enum constant htsjdk.tribble.index.AbstractIndex.IndexType.{name}")
            })
    }
}
impl fmt::Display for IndexType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Counts reported by AbstractIndex. The upstream implementation leaves
/// objects and size at zero, even for nonempty indexes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BlockStats {
    pub total: i64,
    pub empty: i64,
    pub objects: i64,
    pub size: i64,
}

#[derive(Clone, Debug)]
pub struct AbstractIndex<C> {
    version: i32,
    indexed_path: Option<PathBuf>,
    indexed_size: i64,
    pub(super) timestamp: i64,
    md5: Option<String>,
    flags: i32,
    properties: TribbleIndexCreator,
    indices: Vec<C>,
    lookup: HashMap<String, usize>,
}

impl<C: ChrIndex> Default for AbstractIndex<C> {
    fn default() -> Self {
        Self {
            version: Self::VERSION,
            indexed_path: None,
            indexed_size: -1,
            timestamp: -1,
            md5: None,
            flags: 0,
            properties: TribbleIndexCreator::new(),
            indices: Vec::new(),
            lookup: HashMap::new(),
        }
    }
}

impl<C: ChrIndex> AbstractIndex<C> {
    pub const VERSION: i32 = 3;
    pub const MAGIC_NUMBER: i32 = 1480870228;
    pub const INDEX_TYPE: i32 = C::INDEX_TYPE.fileHeaderTypeIdentifier();

    /// The File and Path constructors store an absolute path without
    /// following symbolic links. File attributes are recorded at finalization.
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self {
            indexed_path: Some(absolute_path(path.as_ref())?),
            ..Self::default()
        })
    }

    /// The String constructor accepts a local file URI as well as a path.
    pub fn fromFeatureFile(name: &str) -> io::Result<Self> {
        Self::new(local_path(name)?)
    }

    pub fn withIndices(
        indices: impl IntoIterator<Item = C>,
        path: impl AsRef<Path>,
    ) -> io::Result<Self> {
        let mut result = Self::new(path)?;
        for index in indices {
            result.putChrIndex(index);
        }
        Ok(result)
    }

    /// Copy the header only, as in the parent-index constructor.
    pub fn fromParent(parent: &Self) -> Self {
        Self {
            version: parent.version,
            indexed_path: parent.indexed_path.clone(),
            indexed_size: parent.indexed_size,
            timestamp: parent.timestamp,
            md5: parent.md5.clone(),
            flags: parent.flags,
            properties: parent.properties.clone(),
            ..Self::default()
        }
    }

    pub fn putChrIndex(&mut self, index: C) {
        if let Some(&i) = self.lookup.get(index.getName()) {
            self.indices[i] = index;
        } else {
            self.lookup
                .insert(index.getName().to_owned(), self.indices.len());
            self.indices.push(index);
        }
    }

    pub fn getChrIndices(&self) -> &[C] {
        &self.indices
    }

    pub fn getChrIndex(&self, chr: &str) -> io::Result<&C> {
        self.lookup
            .get(chr)
            .map(|&i| &self.indices[i])
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("getBlocks() called with of unknown contig {chr}"),
                )
            })
    }

    pub fn getChrIndexMut(&mut self, chr: &str) -> Option<&mut C> {
        let &index = self.lookup.get(chr)?;
        self.indices.get_mut(index)
    }

    pub fn getAllBlocks(&self, chr: &str) -> io::Result<Option<&[Block]>> {
        Ok(self.getChrIndex(chr)?.getAllBlocks())
    }

    pub fn getChrIndexClass(&self) -> &'static str {
        C::CLASS_NAME
    }
    pub fn getType(&self) -> i32 {
        Self::INDEX_TYPE
    }
    pub fn hasFileSize(&self) -> bool {
        self.indexed_size != -1
    }
    pub fn hasTimestamp(&self) -> bool {
        self.timestamp != -1
    }
    /// Java checks object identity against its empty-string sentinel.
    /// An empty string decoded from an existing index is a distinct object.
    pub fn hasMD5(&self) -> bool {
        self.md5.is_some()
    }
    pub fn getIndexedFile(&self) -> Option<&Path> {
        self.getIndexedPath()
    }
    pub fn getIndexedPath(&self) -> Option<&Path> {
        self.indexed_path.as_deref()
    }
    pub fn getIndexedFileSize(&self) -> i64 {
        self.indexed_size
    }
    pub fn getIndexedFileTS(&self) -> i64 {
        self.timestamp
    }
    pub fn getIndexedFileMD5(&self) -> &str {
        self.md5.as_deref().unwrap_or_default()
    }
    pub fn getFlags(&self) -> i32 {
        self.flags
    }
    pub fn getVersion(&self) -> i32 {
        self.version
    }
    pub fn setMD5(&mut self, md5: &str) {
        self.md5 = (!md5.is_empty()).then(|| md5.to_owned());
    }

    pub fn finalizeIndex(&mut self) -> io::Result<()> {
        if let Some(path) = &self.indexed_path {
            let wrap =
                |err: io::Error| io::Error::new(err.kind(), RuntimeIOException::withCause(err));
            let metadata = fs::metadata(path).map_err(wrap)?;
            self.indexed_size = metadata.len() as i64;
            self.timestamp = match metadata
                .modified()
                .map_err(wrap)?
                .duration_since(UNIX_EPOCH)
            {
                Ok(delta) => delta.as_millis() as i64,
                Err(error) => -(error.duration().as_nanos().div_ceil(1_000_000) as i64),
            };
        }
        Ok(())
    }

    pub fn validateIndexHeader<R: Read>(
        index_type: i32,
        input: &mut LittleEndianInputStream<R>,
    ) -> io::Result<()> {
        let magic = input.readInt()?;
        if magic != Self::MAGIC_NUMBER {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                TribbleException::new(format!("Unexpected magic number {magic}")),
            ));
        }
        let kind = input.readInt()?;
        if kind != index_type {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                TribbleException::new(format!("Unexpected index type {kind}")),
            ));
        }
        Ok(())
    }

    pub fn fromInputStream(source: impl Read) -> io::Result<Self> {
        let mut input = LittleEndianInputStream::new(source);
        Self::validateIndexHeader(Self::INDEX_TYPE, &mut input)?;
        let mut index = Self::default();
        index.read(&mut input)?;
        Ok(index)
    }

    /// Read after the magic number and type identifier. This overload
    /// closes the supplied little-endian stream on both success and failure.
    pub fn read<R: Read>(&mut self, input: &mut LittleEndianInputStream<R>) -> io::Result<()> {
        let result = self.read_body(input);
        input.close();
        result
    }

    fn read_body<R: Read>(&mut self, input: &mut LittleEndianInputStream<R>) -> io::Result<()> {
        self.version = input.readInt()?;
        self.indexed_path = Some(local_path(&input.readString()?)?);
        self.indexed_size = input.readLong()?;
        self.timestamp = input.readLong()?;
        self.md5 = Some(input.readString()?);
        self.flags = input.readInt()?;
        if self.version < 3 && self.flags & 0x8000 != 0 {
            let n = input.readInt()?;
            if n < 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Size of the sequence dictionary entries is negative",
                ));
            }
            for _ in 0..n {
                input.readString()?;
                input.readInt()?;
            }
        }
        if self.version >= 3 {
            for _ in 0..input.readInt()? {
                self.addProperty(&input.readString()?, &input.readString()?);
            }
        }
        let n = input.readInt()?;
        if n < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Illegal initial capacity: {n}"),
            ));
        }
        self.indices.clear();
        self.lookup.clear();
        for _ in 0..n {
            let mut index = C::default();
            index.read(input)?;
            self.putChrIndex(index);
        }
        Ok(())
    }

    pub fn printIndexInfo(&self) {
        // PrintStream records a write error without throwing it.
        let mut out = io::stdout().lock();
        let path = self.indexed_path.as_deref().unwrap_or(Path::new("null"));
        let _ = writeln!(
            out,
            "Index for {} with {} indices",
            path.display(),
            self.indices.len()
        );
        let stats = self.getBlockStats(true);
        let _ = writeln!(out, "  total blocks {}", stats.total);
        let _ = writeln!(out, "  total empty blocks {}", stats.empty);
    }

    pub fn getBlockStats(&self, log_details: bool) -> BlockStats {
        let mut stats = BlockStats::default();
        for (i, index) in self.indices.iter().enumerate() {
            // Interval indexes return null. A present, empty list on a linear
            // index still contributes a detail line with a NaN percentage.
            let Some(blocks) = index.getAllBlocks() else {
                continue;
            };
            let total = blocks.len() as i64;
            let empty = blocks.iter().filter(|b| b.getSize() == 0).count() as i64;
            stats.total += total;
            stats.empty += empty;
            if log_details {
                // Java prints the map key even if a subsequent read has
                // changed the name stored in the chromosome index.
                let name = index.getName();
                let key = if self.lookup.get(name) == Some(&i) {
                    name
                } else {
                    self.lookup
                        .iter()
                        .find(|(_, pos)| **pos == i)
                        .map_or(name, |(key, _)| key.as_str())
                };
                let _ = writeln!(
                    io::stdout(),
                    "  {key} => {total} blocks, {empty} empty, {}",
                    Self::two_decimals(100.0 * empty as f64 / total as f64)
                );
            }
        }
        stats
    }

    pub fn statsSummary(&self) -> String {
        let BlockStats { total, empty, .. } = self.getBlockStats(false);
        format!(
            "{total:12} blocks ({empty:12} empty ({}%))",
            Self::two_decimals(100.0 * empty as f64 / total as f64)
        )
    }

    // Java Formatter rounds a decimal representation halfway away from zero.
    pub(super) fn two_decimals(value: f64) -> String {
        if value.is_nan() {
            return "NaN".into();
        }
        let sign = if value.is_sign_negative() { "-" } else { "" };
        if value.is_infinite() {
            return format!("{sign}Infinity");
        }
        let decimal = value.abs().to_string();
        let (whole, fraction) = decimal.split_once('.').unwrap_or((&decimal, ""));
        let mut digits = fraction
            .bytes()
            .map(|b| u16::from(b - b'0'))
            .chain(std::iter::repeat(0));
        let cents = digits.next().unwrap() * 10
            + digits.next().unwrap()
            + u16::from(digits.next().unwrap() >= 5);
        if cents == 100 {
            format!(
                "{sign}{}.00",
                whole.parse::<u64>().expect("bounded index statistic") + 1
            )
        } else {
            format!("{sign}{whole}.{cents:02}")
        }
    }
}

impl<C: ChrIndex> Index for AbstractIndex<C> {
    fn getBlocks(&self, chr: &str, start: i32, end: i32) -> io::Result<Vec<Block>> {
        self.getChrIndex(chr)?.getBlocks(start, end)
    }

    fn isCurrentVersion(&self) -> bool {
        self.version == Self::VERSION && self.indices.iter().all(ChrIndex::isCurrentVersion)
    }

    fn getSequenceNames(&self) -> Vec<&str> {
        self.indices.iter().map(ChrIndex::getName).collect()
    }

    fn containsChromosome(&self, chr: &str) -> bool {
        self.lookup.contains_key(chr)
    }

    fn write<W: Write>(&self, output: &mut LittleEndianOutputStream<W>) -> io::Result<()> {
        let path = self
            .getIndexedPath()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing indexed path"))?;
        output.writeInt(Self::MAGIC_NUMBER)?;
        output.writeInt(Self::INDEX_TYPE)?;
        output.writeInt(self.version)?;
        output.writeString(&file_uri(path)?)?;
        output.writeLong(self.indexed_size)?;
        output.writeLong(self.timestamp)?;
        output.writeString(self.getIndexedFileMD5())?;
        output.writeInt(self.flags)?;
        output.writeInt(self.getProperties().len() as i32)?;
        for (key, value) in self.getProperties() {
            output.writeString(key)?;
            output.writeString(value)?;
        }
        output.writeInt(self.indices.len() as i32)?;
        for index in &self.indices {
            index.write(output)?;
        }
        Ok(())
    }

    fn writeBasedOnFeaturePath(&self, path: impl AsRef<Path>) -> io::Result<()> {
        let path = path.as_ref();
        if !path.is_file() {
            let mut uri = file_uri(path)?;
            if path.is_dir() && !uri.ends_with('/') {
                uri.push('/');
            }
            return Err(io::Error::other(format!(
                "Cannot write based on a non-regular file: {uri}"
            )));
        }
        self.writePath(Tribble::indexPath(path)?)
    }

    fn getProperties(&self) -> &[(String, String)] {
        self.properties.getProperties()
    }

    fn equalsIgnoreProperties(&self, other: &Self) -> bool {
        self.version == other.version
            && self.indexed_path == other.indexed_path
            && self.indexed_size == other.indexed_size
            && self.getIndexedFileMD5() == other.getIndexedFileMD5()
            && self.flags == other.flags
            && self.indices.len() == other.indices.len()
            && self.indices.iter().all(|index| {
                other
                    .getChrIndex(index.getName())
                    .is_ok_and(|other| index == other)
            })
    }
}

impl<C: ChrIndex> MutableIndex for AbstractIndex<C> {
    fn addProperty(&mut self, key: &str, value: &str) {
        self.properties.addProperty(key, value);
    }
}
