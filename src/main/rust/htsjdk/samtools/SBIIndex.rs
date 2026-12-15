/*
 * The MIT License
 *
 * Copyright (c) 2018 The Broad Institute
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

//! In-memory splitting index for a BGZF file. File ranges are measured in
//! compressed bytes. The returned chunks use virtual offsets.
#![allow(non_snake_case)]

use super::{
    util::{BinaryCodec, BlockCompressedFilePointerUtil as Pointer, FileExtensions},
    Chunk,
};
use std::{
    fmt,
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

fn hash_step(hash: i32, value: i32) -> i32 {
    hash.wrapping_mul(31).wrapping_add(value)
}

fn hash_long(hash: i32, value: i64) -> i32 {
    hash_step(hash, (value ^ (value >> 32)) as i32)
}

fn hash_bytes(bytes: Option<&[u8]>) -> i32 {
    bytes.map_or(0, |b| {
        b.iter().fold(1, |h, &v| hash_step(h, i32::from(v as i8)))
    })
}

struct SignedBytes<'a>(Option<&'a [u8]>);

impl fmt::Display for SignedBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            None => f.write_str("null"),
            Some(bytes) => f
                .debug_list()
                .entries(bytes.iter().map(|&b| b as i8))
                .finish(),
        }
    }
}

/// The nested HTSJDK `SBIIndex.Header` type. The constructor retains any
/// supplied byte arrays. Files read from disk always contain two 16-byte fields.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct SBIIndexHeader {
    file_length: i64,
    md5: Option<Vec<u8>>,
    uuid: Option<Vec<u8>>,
    records: i64,
    granularity: i64,
}

impl SBIIndexHeader {
    pub fn new(
        file_length: i64,
        md5: impl Into<Option<Vec<u8>>>,
        uuid: impl Into<Option<Vec<u8>>>,
        total_number_of_records: i64,
        granularity: i64,
    ) -> Self {
        Self {
            file_length,
            md5: md5.into(),
            uuid: uuid.into(),
            records: total_number_of_records,
            granularity,
        }
    }

    pub const fn getFileLength(&self) -> i64 {
        self.file_length
    }
    pub fn getMd5(&self) -> Option<&[u8]> {
        self.md5.as_deref()
    }
    pub fn getMd5Mut(&mut self) -> Option<&mut [u8]> {
        self.md5.as_deref_mut()
    }
    pub fn getUuid(&self) -> Option<&[u8]> {
        self.uuid.as_deref()
    }
    pub fn getUuidMut(&mut self) -> Option<&mut [u8]> {
        self.uuid.as_deref_mut()
    }
    pub const fn getTotalNumberOfRecords(&self) -> i64 {
        self.records
    }
    pub const fn getGranularity(&self) -> i64 {
        self.granularity
    }
    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> i32 {
        let base = [self.file_length, self.records, self.granularity]
            .into_iter()
            .fold(1, hash_long);
        hash_step(
            hash_step(base, hash_bytes(self.getMd5())),
            hash_bytes(self.getUuid()),
        )
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for SBIIndexHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Header{{fileLength={}, md5={}, uuid={}, totalNumberOfRecords={}, granularity={}}}",
            self.file_length,
            SignedBytes(self.getMd5()),
            SignedBytes(self.getUuid()),
            self.records,
            self.granularity
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct SBIIndex {
    header: SBIIndexHeader,
    offsets: Vec<i64>,
}

fn corrupt(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

impl SBIIndex {
    pub const FILE_EXTENSION: &'static str = FileExtensions::SBI;
    pub(super) const SBI_MAGIC: [u8; 4] = *b"SBI\x01";

    /// The last offset is the position where the next record would start.
    /// The in-memory constructor only checks that this entry exists.
    pub fn new(header: SBIIndexHeader, virtual_offsets: Vec<i64>) -> Result<Self, String> {
        if virtual_offsets.is_empty() {
            return Err("Invalid SBI format: should contain at least one offset".to_owned());
        }
        Ok(Self {
            header,
            offsets: virtual_offsets,
        })
    }

    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::loadFrom(BufReader::new(File::open(path)?))
    }

    /// Read exactly one index, leaving any trailing data in a borrowed reader.
    pub fn loadFrom(input: impl Read) -> io::Result<Self> {
        let mut codec = BinaryCodec::fromInputStream(input);
        let mut magic = [0; 4];
        codec.readBytes(&mut magic)?;
        if magic != Self::SBI_MAGIC {
            return Err(corrupt(format!(
                "Invalid file header in SBI: {} ({})",
                String::from_utf8_lossy(&magic),
                SignedBytes(Some(&magic))
            )));
        }
        let file_length = codec.readLong()?;
        let mut md5 = vec![0; 16];
        let mut uuid = vec![0; 16];
        codec.readBytes(&mut md5)?;
        codec.readBytes(&mut uuid)?;
        let header =
            SBIIndexHeader::new(file_length, md5, uuid, codec.readLong()?, codec.readLong()?);
        let count = codec.readLong()?;
        if count > i64::from(i32::MAX) {
            return Err(corrupt(
                "Cannot read SBI with more than 2147483647 offsets.",
            ));
        }
        let count = count as i32;
        if count < 0 {
            return Err(corrupt(count.to_string()));
        }
        // Bound the initial allocation for truncated files with large counts.
        let mut offsets = Vec::with_capacity((count as usize).min(8192));
        let mut prev = -1;
        for _ in 0..count {
            let cur = codec.readLong()?;
            if prev > cur {
                return Err(corrupt(format!(
                    "Invalid SBI; offsets not in order: {prev:#x} > {cur:#x}"
                )));
            }
            offsets.push(cur);
            prev = cur;
        }
        Self::new(header, offsets).map_err(corrupt)
    }

    pub fn getHeader(&self) -> &SBIIndexHeader {
        &self.header
    }
    pub fn getHeaderMut(&mut self) -> &mut SBIIndexHeader {
        &mut self.header
    }
    pub fn getGranularity(&self) -> i64 {
        self.header.getGranularity()
    }
    pub fn getVirtualOffsets(&self) -> &[i64] {
        &self.offsets
    }
    pub fn getVirtualOffsetsMut(&mut self) -> &mut [i64] {
        &mut self.offsets
    }
    pub fn size(&self) -> i64 {
        self.offsets.len() as i64
    }
    pub fn dataFileLength(&self) -> i64 {
        self.header.getFileLength()
    }

    /// Map consecutive compressed ranges to nonempty record-aligned chunks.
    pub fn split(&self, split_size: i64) -> Result<Vec<Chunk>, String> {
        if split_size <= 0 {
            return Err(format!("Split size must be positive: {split_size}"));
        }
        let mut chunks = Vec::new();
        let mut start = 0i64;
        while start < self.dataFileLength() {
            let end = start.wrapping_add(split_size);
            if let Some(chunk) = self.getChunk(start, end)? {
                chunks.push(chunk);
            }
            start = end;
        }
        Ok(chunks)
    }

    pub fn getChunk(&self, start: i64, end: i64) -> Result<Option<Chunk>, String> {
        if start >= end {
            return Err(format!(
                "Split start ({start}) must be less than end ({end})"
            ));
        }
        let last = Pointer::getBlockAddress(self.offsets[self.offsets.len() - 1]);
        let from = Pointer::makeFilePointerAtStart(start.min(last))?;
        let to = Pointer::makeFilePointerAtStart(end.min(last))?;
        let first = self.ceiling(from)?;
        let limit = self.ceiling(to)?;
        Ok((first != limit).then(|| Chunk::new(first, limit)))
    }

    fn ceiling(&self, value: i64) -> Result<i64, String> {
        // Use the same midpoint as Arrays.binarySearch, including when a
        // caller has mutated the in-memory offset array.
        let (mut low, mut high) = (0, self.offsets.len());
        while low < high {
            let mid = low + (high - low - 1) / 2;
            match self.offsets[mid].cmp(&value) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return Ok(value),
            }
        }
        self.offsets.get(low).copied().ok_or_else(|| {
            format!(
                "No virtual offset found for virtual file pointer {}, last virtual offset {}",
                Pointer::asString(value),
                Pointer::asString(self.offsets[self.offsets.len() - 1])
            )
        })
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }
    pub fn hashCode(&self) -> i32 {
        let header = hash_step(1, self.header.hashCode());
        hash_step(header, self.offsets.iter().copied().fold(1, hash_long))
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for SBIIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "SBIIndex{{header={}, numVirtualOffsets={}, virtualOffsets=[",
            self.header,
            self.offsets.len()
        )?;
        for (i, offset) in self.offsets.iter().take(30).enumerate() {
            if i != 0 {
                f.write_str(", ")?;
            }
            write!(f, "{offset}")?;
        }
        if self.offsets.len() > 30 {
            f.write_str(", ...")?;
        }
        f.write_str("]}")
    }
}
