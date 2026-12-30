/*
 * The MIT License
 *
 * Copyright (c) 2010 The Broad Institute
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

//! Sequential little-endian writer for BAI. Metadata uses bin 37450 and
//! contains two pairs of 64-bit values even though the counts are Java ints.
#![allow(non_snake_case)]

use super::{
    util::BinaryCodec, BAMFileConstants, BAMIndexContent, BAMIndexMetaData, BAMIndexWriter, Bin,
    GenomicIndexUtil, SAMException,
};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

// Only completed references and explicit close flush a BAI. On early
// return, do not publish a buffered header or incomplete reference.
struct IndexFile(Option<BufWriter<File>>);
impl Write for IndexFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.as_mut().expect("open index").write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.as_mut().expect("open index").flush()
    }
}
impl Drop for IndexFile {
    fn drop(&mut self) {
        if let Some(writer) = self.0.take() {
            drop(writer.into_parts());
        }
    }
}

// A BufferedOutputStream can accept more index words after its file
// channel has closed. The next nonempty flush fails. Remember only the
// number of pending bytes, without retaining or reopening the file.
#[derive(Default)]
struct ClosedIndexFile(usize);
impl Write for ClosedIndexFile {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > super::Defaults::NON_ZERO_BUFFER_SIZE as usize - self.0 {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.0 += data.len();
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.0 == 0 {
            Ok(())
        } else {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }
}

fn codec_error(error: io::Error) -> SAMException {
    SAMException::withMessageAndCause(error.to_string(), error)
}

enum OutputState {
    Owned,
    BorrowedReusable,
    ClosedFile,
}

pub struct BinaryBAMIndexWriter<'a> {
    codec: BinaryCodec<'a>,
    count: i32,
    references: i32,
    state: OutputState,
}
impl<'a> BinaryBAMIndexWriter<'a> {
    pub fn new(nRef: i32, output: impl Write + 'a) -> Result<Self, SAMException> {
        Self::start(nRef, BinaryCodec::fromOutputStream(output))
            .map_err(|e| SAMException::withMessageAndCause("Exception opening output stream", e))
    }
    /// Borrow a sink whose Java counterpart stays writable after close,
    /// such as ByteArrayOutputStream. Every close flushes the sink. Ownership
    /// remains with the caller. Use new or fromFile for closing outputs.
    pub fn fromReusableStream(nRef: i32, output: &'a mut impl Write) -> Result<Self, SAMException> {
        let mut writer = Self::new(nRef, output)?;
        writer.state = OutputState::BorrowedReusable;
        Ok(writer)
    }

    pub fn fromFile(nRef: i32, path: impl AsRef<Path>) -> Result<Self, SAMException> {
        let path = path.as_ref();
        BinaryCodec::open_output(path, |writer| IndexFile(Some(writer)))
            .and_then(|codec| Self::start(nRef, codec))
            .map_err(|e| {
                SAMException::withMessageAndCause(
                    format!("Exception opening output file {}", path.display()),
                    e,
                )
            })
    }
    fn start(references: i32, mut codec: BinaryCodec<'a>) -> io::Result<Self> {
        Self::writeHeader(&mut codec, references)?;
        Ok(Self {
            codec,
            count: 0,
            references,
            state: OutputState::Owned,
        })
    }
    fn writeHeader(codec: &mut BinaryCodec<'_>, references: i32) -> io::Result<()> {
        codec.writeBytes(&BAMFileConstants::BAM_INDEX_MAGIC)?;
        codec.writeInt(references)
    }
    fn writeNullContent(&mut self) -> Result<(), SAMException> {
        self.codec.writeLong(0).map_err(codec_error)
    }
    pub fn getNumberOfReferences(&self) -> i32 {
        self.references
    }
    fn writeBin(&mut self, bin: &Bin) -> Result<(), SAMException> {
        let number = bin.getBinNumber();
        if number >= GenomicIndexUtil::MAX_BINS {
            return Err(SAMException::withMessage(format!(
                "Unexpected bin number when writing bam index {number}"
            )));
        }
        let chunks = bin.getChunkList();
        self.codec.writeInt(number).map_err(codec_error)?;
        self.codec
            .writeInt(chunks.len() as i32)
            .map_err(codec_error)?;
        for chunk in chunks {
            self.codec
                .writeLong(chunk.getChunkStart())
                .map_err(codec_error)?;
            self.codec
                .writeLong(chunk.getChunkEnd())
                .map_err(codec_error)?;
        }
        Ok(())
    }
    fn writeChunkMetaData(&mut self, meta: &BAMIndexMetaData) -> io::Result<()> {
        self.codec.writeInt(GenomicIndexUtil::MAX_BINS)?;
        self.codec.writeInt(2)?;
        self.codec.writeLong(meta.getFirstOffset())?;
        self.codec.writeLong(meta.getLastOffset())?;
        self.codec
            .writeLong(i64::from(meta.getAlignedRecordCount()))?;
        self.codec
            .writeLong(i64::from(meta.getUnalignedRecordCount()))
    }
    pub fn writeReference(
        &mut self,
        content: Option<&BAMIndexContent>,
    ) -> Result<(), SAMException> {
        let Some(index) = content else {
            self.writeNullContent()?;
            self.count = self.count.wrapping_add(1);
            return Ok(());
        };
        let reference = index.getReferenceSequence();
        if reference != self.count {
            return Err(SAMException::withMessage(format!(
                "Unexpectedly writing reference {reference}, expecting reference {}",
                self.count
            )));
        }
        self.count = self.count.wrapping_add(1);
        let n = index.getNumberOfNonNullBins();
        if n == 0 {
            return self.writeNullContent();
        }
        let meta = index.getMetaData();
        self.codec
            .writeInt(n.wrapping_add(i32::from(meta.is_some())))
            .map_err(codec_error)?;
        for bin in index.getBins().iterator() {
            if bin.getBinNumber() != GenomicIndexUtil::MAX_BINS {
                self.writeBin(bin)?;
            }
        }
        if let Some(meta) = meta {
            self.writeChunkMetaData(meta).map_err(codec_error)?;
        }
        let Some(linear) = index.getLinearIndexOrNull() else {
            return self.codec.writeInt(0).map_err(codec_error);
        };
        let start = linear.getIndexStart();
        let entries = linear.getIndexEntries();
        self.codec
            .writeInt(start.wrapping_add(entries.len() as i32))
            .map_err(codec_error)?;
        for _ in 0..start {
            self.codec.writeLong(0).map_err(codec_error)?;
        }
        for &offset in entries {
            self.codec.writeLong(offset).map_err(codec_error)?;
        }
        if let Some(stream) = self.codec.getOutputStream() {
            stream.flush().map_err(|e| {
                SAMException::withMessageAndCause(
                    format!("IOException in BinaryBAMIndexWriter reference {reference}"),
                    e,
                )
            })?;
        }
        Ok(())
    }
    pub fn writeNoCoordinateRecordCount(
        &mut self,
        count: impl Into<Option<i64>>,
    ) -> Result<(), SAMException> {
        self.codec
            .writeLong(count.into().unwrap_or(0))
            .map_err(codec_error)
    }
    pub fn close(&mut self) -> Result<(), SAMException> {
        if matches!(self.state, OutputState::BorrowedReusable) {
            return self
                .codec
                .getOutputStream()
                .expect("borrowed output")
                .flush()
                .map_err(codec_error);
        }
        if matches!(self.state, OutputState::ClosedFile) {
            return self
                .codec
                .getOutputStream()
                .expect("closed file state")
                .flush()
                .map_err(|e| SAMException::withOptionalMessageAndCause(None, Some(Box::new(e))));
        }
        self.codec.close().map_err(codec_error)?;
        if self.codec.getOutputFileName().is_some() {
            self.codec.setOutputStream(ClosedIndexFile::default());
            self.state = OutputState::ClosedFile;
        }
        Ok(())
    }
}
impl BAMIndexWriter for BinaryBAMIndexWriter<'_> {
    fn writeReference(&mut self, content: Option<&BAMIndexContent>) -> Result<(), SAMException> {
        Self::writeReference(self, content)
    }
    fn writeNoCoordinateRecordCount(&mut self, count: Option<i64>) -> Result<(), SAMException> {
        Self::writeNoCoordinateRecordCount(self, count)
    }
    fn close(&mut self) -> Result<(), SAMException> {
        Self::close(self)
    }
}
