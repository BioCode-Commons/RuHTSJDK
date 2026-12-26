/*
 * The MIT License (MIT)
 *
 * Copyright (c) 2017 Daniel Gomez-Sanchez
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

//! Little-endian .gzi index I/O, lookup, file scanning and incremental indexing.
#![allow(non_snake_case)]

use super::{
    BlockCompressedFilePointerUtil as Pointer, BlockCompressedInputStream,
    BlockCompressedStreamConstants, FileExtensions,
};
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

// The original scan narrows the sum to a signed int after each addition.
// Wide offsets are an explicit extension of that API, using the same wire format.
#[derive(Clone, Copy)]
enum Offset {
    Compatible(i32),
    Wide(i64),
}
impl Offset {
    fn value(self) -> i64 {
        match self {
            Self::Compatible(n) => i64::from(n),
            Self::Wide(n) => n,
        }
    }

    fn advance(self, n: i64) -> Result<Self, String> {
        match self {
            Self::Compatible(old) => Ok(Self::Compatible(old.wrapping_add(n as i32))),
            Self::Wide(_) if n < 0 => Err(format!("negative uncompressed block size: {n}")),
            Self::Wide(old) => old
                .checked_add(n)
                .map(Self::Wide)
                .ok_or_else(|| "uncompressed offset exceeds i64::MAX".to_owned()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct IndexEntry {
    compressed: i64,
    uncompressed: i64,
}

impl IndexEntry {
    fn new(compressed: i64, uncompressed: i64) -> Result<Self, String> {
        if compressed < 0 {
            return Err(format!("negative compressed offset: {compressed}"));
        }
        if uncompressed < 0 {
            return Err(format!("negative uncompressed offset: {uncompressed}"));
        }
        Ok(Self {
            compressed,
            uncompressed,
        })
    }

    pub const fn getCompressedOffset(&self) -> i64 {
        self.compressed
    }

    pub const fn getUncompressedOffset(&self) -> i64 {
        self.uncompressed
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> i32 {
        let hash = |value: i64| (value ^ (value >> 32)) as i32;
        hash(self.compressed)
            .wrapping_mul(31)
            .wrapping_add(hash(self.uncompressed))
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for IndexEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The upstream representation intentionally ends with a parenthesis.
        let (c, u) = (self.compressed, self.uncompressed);
        write!(
            f,
            "IndexEntry={{compressed={c}(0x{c:x}),uncompressed={u}(0x{u:x})"
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct GZIIndex {
    entries: Vec<IndexEntry>,
}

impl GZIIndex {
    pub const DEFAULT_EXTENSION: &'static str = FileExtensions::GZI;

    /// The first block is implicit in a loaded GZI index.
    pub fn getNumberOfBlocks(&self) -> i32 {
        (self.entries.len() as i32).wrapping_add(1)
    }

    pub fn getIndexEntries(&self) -> &[IndexEntry] {
        &self.entries
    }

    pub fn getVirtualOffsetForSeek(&self, offset: i64) -> Result<i64, String> {
        if offset == 0 {
            return Pointer::makeFilePointer(0, 0);
        }
        if offset < 0 {
            return Err(format!("negative uncompressed offset: {offset}"));
        }
        let (address, within) = match self
            .entries
            .binary_search_by_key(&offset, |e| e.uncompressed)
        {
            Ok(i) => (self.entries[i].compressed, 0),
            Err(0) => (0, offset),
            Err(i) => {
                let block = self.entries[i - 1];
                (block.compressed, offset - block.uncompressed)
            }
        };
        let within = i32::try_from(within)
            .map_err(|_| "Cannot handle offsets within blocks larger than 2147483647".to_owned())?;
        Pointer::makeFilePointer(address, within)
    }

    pub fn equals(&self, other: &Self) -> bool {
        self == other
    }

    pub fn hashCode(&self) -> i32 {
        self.entries.iter().fold(1i32, |hash, entry| {
            hash.wrapping_mul(31).wrapping_add(entry.hashCode())
        })
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }

    pub fn writeIndex(&self, output: impl AsRef<Path>) -> io::Result<()> {
        self.writeIndexTo(BufWriter::new(File::create(output)?))
    }

    /// Consumes and flushes the writer. Pass a mutable reference to retain ownership.
    pub fn writeIndexTo(&self, output: impl Write) -> io::Result<()> {
        write_entries(&self.entries, output)
    }

    pub fn loadIndex(index_path: impl AsRef<Path>) -> io::Result<Self> {
        let path = index_path.as_ref();
        let input = BufReader::new(File::open(path)?);
        let source = file_uri(path)?;
        Self::loadIndexFrom(Some(&source), input)
    }

    /// Stream and readable-channel overloads. Decode entries incrementally to
    /// avoid allocating the entire declared length on a truncated input.
    pub fn loadIndexFrom(source: Option<&str>, mut input: impl Read) -> io::Result<Self> {
        let corrupt = |message: &str| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Corrupted index file: {message} ({})",
                    source.unwrap_or("unknown")
                ),
            )
        };
        let mut word = [0; 8];
        if let Err(error) = input.read_exact(&mut word) {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                return Err(corrupt("less than 8bytes"));
            }
            return Err(error);
        }
        let count = i64::from_le_bytes(word);
        let count = i32::try_from(count).map_err(|_| {
            corrupt(&format!(
                "HTSJDK cannot handle more than 2147483647 entries in .gzi index, but found {count}"
            ))
        })?;
        if count < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Illegal Capacity: {count}"),
            ));
        }
        let mut entries: Vec<IndexEntry> = Vec::new();
        for _ in 0..count {
            let mut read_word = || -> io::Result<i64> {
                input.read_exact(&mut word).map_err(|error| {
                    if error.kind() == io::ErrorKind::UnexpectedEof {
                        io::Error::new(io::ErrorKind::UnexpectedEof, "BufferUnderflowException")
                    } else {
                        error
                    }
                })?;
                Ok(i64::from_le_bytes(word))
            };
            let entry =
                IndexEntry::new(read_word()?, read_word()?).map_err(|reason| corrupt(&reason))?;
            if let Some(previous) = entries.last() {
                if previous.compressed >= entry.compressed
                    || previous.uncompressed >= entry.uncompressed
                {
                    return Err(corrupt(&format!(
                        "index entries in misplaced order - {previous} vs {entry}"
                    )));
                }
            } else if entry.compressed == 0 && entry.uncompressed == 0 {
                return Err(corrupt("first block index entry should not be present"));
            }
            entries.push(entry);
        }
        Ok(Self { entries })
    }

    /// Scan a BGZF file without writing a sidecar. Like HTSJDK, record the
    /// pointer after each nonempty block, including the final data block.
    pub fn buildIndex(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::scan(path.as_ref(), Offset::Compatible(0))
    }

    /// Use checked 64-bit uncompressed offsets, including beyond 2 GiB.
    /// The resulting index uses the same little-endian pairs as buildIndex.
    /// Entry count and BGZF virtual pointer limits are unchanged.
    pub fn buildIndex64(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::scan(path.as_ref(), Offset::Wide(0))
    }

    fn scan(path: &Path, mut offset: Offset) -> io::Result<Self> {
        let input = BufReader::new(File::open(path)?);
        let mut stream = BlockCompressedInputStream::new(input);
        let mut scratch = vec![0; BlockCompressedStreamConstants::MAX_COMPRESSED_BLOCK_SIZE];
        let mut entries = Vec::new();
        loop {
            let available = stream.available()?;
            if available <= 0 {
                break;
            }
            let size = (available as usize).min(scratch.len());
            let n = stream.readBuffer(&mut scratch[..size])?;
            if n <= 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            offset = offset
                .advance(i64::from(n))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            if stream.endOfBlock() {
                let address = Pointer::getBlockAddress(stream.getFilePointer());
                entries.push(
                    IndexEntry::new(address, offset.value())
                        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?,
                );
            }
        }
        stream.close()?;
        Ok(Self { entries })
    }

    /// Write the sibling .gzi file. With overwrite disabled create the file
    /// exclusively, including when a concurrent creator wins during the scan.
    pub fn createIndex(path: impl AsRef<Path>, overwrite: bool) -> io::Result<Self> {
        Self::create_with_offset(path.as_ref(), overwrite, Offset::Compatible(0))
    }

    /// Build and save a .gzi sidecar using checked 64-bit logical offsets.
    pub fn createIndex64(path: impl AsRef<Path>, overwrite: bool) -> io::Result<Self> {
        Self::create_with_offset(path.as_ref(), overwrite, Offset::Wide(0))
    }

    fn create_with_offset(path: &Path, overwrite: bool, offset: Offset) -> io::Result<Self> {
        let dest = Self::resolveIndexNameForBgzipFile(path);
        let occupied = || {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "Index file {} already exists for {}",
                    dest.display(),
                    path.display()
                ),
            )
        };
        if !overwrite && dest.try_exists()? {
            return Err(occupied());
        }
        let index = Self::scan(path, offset)?;
        let file = if overwrite {
            File::create(&dest)?
        } else {
            File::create_new(&dest).map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    occupied()
                } else {
                    e
                }
            })?
        };
        index.writeIndexTo(BufWriter::new(file))?;
        Ok(index)
    }

    pub fn resolveIndexNameForBgzipFile(path: impl AsRef<Path>) -> PathBuf {
        let mut result = path.as_ref().as_os_str().to_os_string();
        result.push(Self::DEFAULT_EXTENSION);
        PathBuf::from(result)
    }
}

/// Java's UnixPath.toAbsolutePath preserves explicit "." components.
/// Their spelling is part of the feature URI recorded in a Tribble header.
pub(crate) fn absolute_path(path: &Path) -> io::Result<std::path::PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        if path
            .as_os_str()
            .as_bytes()
            .split(|c| *c == b'/')
            .any(|p| p == b".")
        {
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()?.join(path)
            };
            let mut bytes = absolute.into_os_string().into_vec();
            bytes.dedup_by(|a, b| *a == b'/' && *b == b'/');
            if bytes.len() > 1 && bytes.last() == Some(&b'/') {
                bytes.pop();
            }
            return Ok(std::ffi::OsString::from_vec(bytes).into());
        }
    }
    std::path::absolute(path)
}

pub(crate) fn file_uri(path: &Path) -> io::Result<String> {
    use std::fmt::Write;
    let path = absolute_path(path)?;
    let mut uri = String::from(if cfg!(windows) { "file:///" } else { "file://" });
    for &byte in path.as_os_str().as_encoded_bytes() {
        if cfg!(windows) && byte == b'\\' {
            uri.push('/');
        } else if byte.is_ascii_alphanumeric() || b"-._~/:!$&'()*+,;=@".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
    Ok(uri)
}

impl fmt::Display for GZIIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GZIIndex:")?;
        for (i, entry) in self.entries.iter().enumerate() {
            if i != 0 {
                f.write_str(", ")?;
            }
            write!(f, "{entry}")?;
        }
        Ok(())
    }
}

fn write_entries(entries: &[IndexEntry], mut output: impl Write) -> io::Result<()> {
    let count = i32::try_from(entries.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "integer overflow"))?;
    output.write_all(&i64::from(count).to_le_bytes())?;
    for entry in entries {
        output.write_all(&entry.compressed.to_le_bytes())?;
        output.write_all(&entry.uncompressed.to_le_bytes())?;
    }
    output.flush()
}

/// Incremental writer. Each call adds one entry, including a supplied initial
/// (0, 0) entry. HTSJDK's separate loadIndex method rejects that explicit entry.
pub struct GZIIndexer<W: Write> {
    offset: Offset,
    implicit_first: bool,
    output: Option<W>,
    entries: Vec<IndexEntry>,
}

impl GZIIndexer<BufWriter<File>> {
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        Ok(Self::new(BufWriter::new(File::create(path)?)))
    }
}

impl<W: Write> GZIIndexer<W> {
    pub fn new(output: W) -> Self {
        Self::with_offset(output, Offset::Compatible(0), false)
    }

    /// A checked 64-bit accumulator. Like new, this records each supplied
    /// block start explicitly. Use addIndexer64 on the BGZF writer when
    /// the first start should be implicit in a loadable sidecar.
    pub fn new64(output: W) -> Self {
        Self::with_offset(output, Offset::Wide(0), false)
    }

    pub(super) fn for_stream64(output: W) -> Self {
        Self::with_offset(output, Offset::Wide(0), true)
    }

    fn with_offset(output: W, offset: Offset, implicit_first: bool) -> Self {
        Self {
            offset,
            implicit_first,
            output: Some(output),
            entries: Vec::new(),
        }
    }

    pub fn addGzipBlock(
        &mut self,
        compressed_offset: i64,
        uncompressed_size: i64,
    ) -> Result<(), String> {
        let entry = IndexEntry::new(compressed_offset, self.offset.value())?;
        self.offset = self.offset.advance(uncompressed_size)?;
        if !self.implicit_first || entry.compressed != 0 || entry.uncompressed != 0 {
            self.entries.push(entry);
        }
        Ok(())
    }

    /// Explicit close writes the complete index and flushes the writer.
    pub fn close(&mut self) -> io::Result<()> {
        if let Some(output) = self.output.take() {
            write_entries(&self.entries, output)?;
        }
        Ok(())
    }
}
