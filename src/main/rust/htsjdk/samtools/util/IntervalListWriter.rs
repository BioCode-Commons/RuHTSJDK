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
    Interval,
};
use flate2::{write::GzEncoder, Compression};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

enum Destination {
    Plain(BufWriter<File>),
    Gzip(Box<BufWriter<GzEncoder<File>>>),
}

impl Destination {
    fn writer(&mut self) -> &mut dyn Write {
        match self {
            Self::Plain(w) => w,
            Self::Gzip(w) => w,
        }
    }
}

pub struct IntervalListWriter {
    out: Option<Destination>,
}

impl IntervalListWriter {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::withHeader(path, None)
    }

    pub fn withHeader<'a>(
        path: impl AsRef<Path>,
        header: impl Into<Option<&'a SAMFileHeader>>,
    ) -> io::Result<Self> {
        let path = path.as_ref();
        let file = File::create(path)?;
        let mut out = if Self::gzip(path) {
            Destination::Gzip(Box::new(BufWriter::with_capacity(
                128 * 1024,
                GzEncoder::new(file, Compression::new(5)),
            )))
        } else {
            Destination::Plain(BufWriter::with_capacity(128 * 1024, file))
        };
        if let Some(header) = header.into() {
            SAMTextHeaderCodec::new().encode(&mut out.writer(), header)?;
        }
        Ok(Self { out: Some(out) })
    }

    pub(super) fn gzip(path: &Path) -> bool {
        path.file_name().is_some_and(|n| {
            [".gz", ".gzip", ".bfq"]
                .iter()
                .any(|suffix| n.to_string_lossy().ends_with(*suffix))
        })
    }

    fn closed() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "Stream closed")
    }

    pub fn write(&mut self, interval: &Interval) -> io::Result<()> {
        let writer = self.out.as_mut().ok_or_else(Self::closed)?.writer();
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
        self.out
            .as_mut()
            .ok_or_else(Self::closed)?
            .writer()
            .flush()?;
        if let Some(Destination::Gzip(mut w)) = self.out.take() {
            w.get_mut().try_finish()?;
        }
        Ok(())
    }
}
