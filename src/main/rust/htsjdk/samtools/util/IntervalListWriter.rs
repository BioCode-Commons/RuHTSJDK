/*
 * The MIT License
 *
 * Copyright (c) 2014 The Broad Institute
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

//! Buffered five-column interval lists with optional SAM headers.
//! The suffix chooses ordinary or gzip output as in HTSJDK IOUtil.
#![allow(non_snake_case)]

use super::{
    super::{SAMFileHeader, SAMTextHeaderCodec},
    Interval, RuntimeIOException,
};
use crate::htsjdk::samtools::util::closed;
use std::{
    io::{self, BufWriter, Write},
    path::Path,
};

pub struct IntervalListWriter {
    out: Option<BufWriter<super::IOUtilOutput>>,
}

impl IntervalListWriter {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::withHeader(path, None)
    }

    pub fn withHeader<'a>(
        path: impl AsRef<Path>,
        header: impl Into<Option<&'a SAMFileHeader>>,
    ) -> io::Result<Self> {
        Self::open(path.as_ref(), header.into(), false)
    }

    pub(super) fn open(
        path: &Path,
        header: Option<&SAMFileHeader>,
        bulk: bool,
    ) -> io::Result<Self> {
        let mut out = if bulk {
            super::IOUtil::openFileForBulkWriting(path)
        } else {
            super::IOUtil::openFileForWriting(path)
                .map(|file| BufWriter::with_capacity(128 * 1024, file))
        }
        .map_err(|e| {
            io::Error::new(
                e.getCause().map_or(io::ErrorKind::Other, io::Error::kind),
                e,
            )
        })?;
        if let Some(header) = header {
            SAMTextHeaderCodec::new()
                .encode(&mut out, header)
                .map_err(|e| io::Error::new(e.kind(), RuntimeIOException::withCause(e)))?;
        }
        Ok(Self { out: Some(out) })
    }

    pub fn write(&mut self, interval: &Interval) -> io::Result<()> {
        let writer = self.out.as_mut().ok_or_else(closed)?;
        let contig = interval.getContig().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Cannot invoke \"String.length()\" because \"str\" is null",
            )
        })?;
        writeln!(
            writer,
            "{}\t{}\t{}\t{}\t{}",
            contig,
            interval.getStart(),
            interval.getEnd(),
            interval.getStrand().encode(),
            interval.getName().unwrap_or(".")
        )
    }

    /// Explicit close reports buffered write errors and finalizes the gzip trailer.
    pub fn close(&mut self) -> io::Result<()> {
        let mut out = self.out.take().ok_or_else(closed)?;
        out.flush()?;
        out.get_mut().close()?;
        Ok(())
    }
}
