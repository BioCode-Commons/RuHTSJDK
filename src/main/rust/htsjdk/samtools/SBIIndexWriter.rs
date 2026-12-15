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

//! Incremental SBI writer. Offsets are spooled to disk until the final count
//! is known, so memory use stays bounded even at granularity one.
#![allow(non_snake_case)]

use super::{util::BinaryCodec, SBIIndex, SBIIndexHeader};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, ErrorKind, Seek, Write},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message.into())
}

fn closed() -> io::Error {
    io::Error::new(ErrorKind::BrokenPipe, "Stream closed")
}

// On platforms that cannot unlink an open file the path guard outlives the
// handle, including on early return or when a writer is abandoned.
struct TempPath(PathBuf);
impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn temporary_offsets() -> io::Result<(File, Option<TempPath>)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let directory = std::env::temp_dir();
    let process = std::process::id();
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("offsets-{process}-{id}.headerless.sbi"));
        match opts.open(&path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    fs::remove_file(path)?;
                    return Ok((file, None));
                }
                #[cfg(not(unix))]
                return Ok((file, Some(TempPath(path))));
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

pub struct SBIIndexWriter<W: Write> {
    output: Option<W>,
    granularity: i64,
    offsets: Option<BufWriter<File>>,
    temp_path: Option<TempPath>,
    previous: i64,
    records: i64,
    count: i64,
}

impl<W: Write> SBIIndexWriter<W> {
    pub const DEFAULT_GRANULARITY: i64 = 4096;
    pub(super) const EMPTY_MD5: [u8; 16] = [0; 16];
    pub(super) const EMPTY_UUID: [u8; 16] = [0; 16];

    pub fn new(output: W) -> io::Result<Self> {
        Self::withGranularity(output, Self::DEFAULT_GRANULARITY)
    }

    pub fn withGranularity(output: W, granularity: i64) -> io::Result<Self> {
        let (file, temp_path) = temporary_offsets()?;
        Ok(Self {
            output: Some(output),
            granularity,
            offsets: Some(BufWriter::new(file)),
            temp_path,
            previous: -1,
            records: 0,
            count: 0,
        })
    }

    /// Only selected records participate in the monotonicity check. The
    /// post-increment of recordCount takes effect even if the check fails.
    pub fn processRecord(&mut self, virtual_offset: i64) -> io::Result<()> {
        let ordinal = self.records;
        self.records = ordinal.wrapping_add(1);
        if self.granularity == 0 {
            return Err(invalid("/ by zero"));
        }
        if ordinal.wrapping_rem(self.granularity) == 0 {
            self.writeVirtualOffset(virtual_offset)?;
        }
        Ok(())
    }

    pub(super) fn writeVirtualOffset(&mut self, offset: i64) -> io::Result<()> {
        if self.previous > offset {
            return Err(invalid(format!(
                "Offsets not in order: {:#x} > {offset:#x}",
                self.previous
            )));
        }
        self.offsets
            .as_mut()
            .ok_or_else(closed)?
            .write_all(&offset.to_le_bytes())?;
        self.count = self.count.wrapping_add(1);
        self.previous = offset;
        Ok(())
    }

    pub fn finish(&mut self, final_virtual_offset: i64, data_file_length: i64) -> io::Result<()> {
        self.finishWithMetadata(final_virtual_offset, data_file_length, None, None)
    }

    /// Supply a 16-byte digest and UUID or omit either field to write zeros.
    pub fn finishWithMetadata(
        &mut self,
        final_virtual_offset: i64,
        data_file_length: i64,
        md5: Option<&[u8]>,
        uuid: Option<&[u8]>,
    ) -> io::Result<()> {
        let md5 = md5.unwrap_or(&Self::EMPTY_MD5);
        let uuid = uuid.unwrap_or(&Self::EMPTY_UUID);
        if md5.len() != 16 {
            return Err(invalid(format!("Invalid MD5 length: {}", md5.len())));
        }
        if uuid.len() != 16 {
            return Err(invalid(format!("Invalid UUID length: {}", uuid.len())));
        }
        let header = SBIIndexHeader::new(
            data_file_length,
            md5.to_vec(),
            uuid.to_vec(),
            self.records,
            self.granularity,
        );
        self.finishWithHeader(&header, final_virtual_offset)
    }

    pub(super) fn finishWithHeader(
        &mut self,
        header: &SBIIndexHeader,
        final_virtual_offset: i64,
    ) -> io::Result<()> {
        self.writeVirtualOffset(final_virtual_offset)?;
        let _path = self.temp_path.take();
        let mut offsets = self
            .offsets
            .take()
            .ok_or_else(closed)?
            .into_inner()
            .map_err(|e| e.into_error())?;
        offsets.rewind()?;
        let mut codec = BinaryCodec::fromOutputStream(self.output.take().ok_or_else(closed)?);
        codec.writeBytes(&SBIIndex::SBI_MAGIC)?;
        codec.writeLong(header.getFileLength())?;
        codec.writeBytes(header.getMd5().ok_or_else(|| invalid("null md5"))?)?;
        codec.writeBytes(header.getUuid().ok_or_else(|| invalid("null uuid"))?)?;
        codec.writeLong(header.getTotalNumberOfRecords())?;
        codec.writeLong(header.getGranularity())?;
        codec.writeLong(self.count)?;
        io::copy(&mut offsets, codec.getOutputStream().ok_or_else(closed)?)?;
        codec.close()
    }
}
