/*
 * The MIT License
 *
 * Copyright (c) 2019 The Broad Institute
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

//! Write a BAM stream with optional BAI and splitting indexes.
//!
//! BAI construction trails encoding by one record. Finishing flushes the
//! compressed data before the final span is attached, so the last end pointer
//! is a block boundary suitable for concatenation. Shared handles expose these
//! delayed source updates to the caller via SAMFileSource::getSpan with
//! SharedBAMFileSpan. Do not hold the record lock during a writer operation.
#![allow(non_snake_case)]

use super::{
    util::{BinaryCodec, BlockCompressedOutputStream},
    BAMFileWriter, BAMIndexer, BAMRecord, BAMRecordCodec, BAMRecordError, Chunk, SAMException,
    SAMFileHeader, SAMFileSource, SAMRecord, SAMRecordError, SAMWriterError, SBIIndexWriter,
    SharedBAMFileSpan,
};
use std::{
    cell::Cell,
    fmt,
    io::{self, Write},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard, TryLockError},
};

type Result<T> = std::result::Result<T, BAMStreamWriterError>;

#[derive(Debug)]
pub enum BAMStreamWriterError {
    Writer(SAMWriterError),
    Index(SAMException),
    Arithmetic,
}
impl BAMStreamWriterError {
    pub fn className(&self) -> &'static str {
        match self {
            Self::Writer(e) => e.className(),
            Self::Index(e) => e.getClassName(),
            Self::Arithmetic => "java.lang.ArithmeticException",
        }
    }
    pub fn getMessage(&self) -> Option<String> {
        match self {
            Self::Writer(e) => e.getMessage(),
            Self::Index(e) => e.getMessage().map(str::to_owned),
            Self::Arithmetic => Some("/ by zero".into()),
        }
    }
}
impl fmt::Display for BAMStreamWriterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Writer(e) => fmt::Display::fmt(e, f),
            Self::Index(e) => fmt::Display::fmt(e, f),
            Self::Arithmetic => f.write_str("/ by zero"),
        }
    }
}
impl std::error::Error for BAMStreamWriterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Writer(e) => Some(e),
            Self::Index(e) => Some(e),
            Self::Arithmetic => None,
        }
    }
}
impl From<SAMWriterError> for BAMStreamWriterError {
    fn from(e: SAMWriterError) -> Self {
        Self::Writer(e)
    }
}
impl From<SAMException> for BAMStreamWriterError {
    fn from(e: SAMException) -> Self {
        Self::Index(e)
    }
}
impl From<BAMRecordError> for BAMStreamWriterError {
    fn from(e: BAMRecordError) -> Self {
        Self::Writer(e.into())
    }
}
impl From<io::Error> for BAMStreamWriterError {
    fn from(e: io::Error) -> Self {
        Self::Writer(e.into())
    }
}

struct CountingOutput<W> {
    sink: W,
    length: Rc<Cell<i64>>,
}
impl<W: Write> Write for CountingOutput<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = self.sink.write(bytes)?;
        self.length.set(self.length.get().wrapping_add(n as i64));
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.sink.flush()
    }
}

enum Alignment {
    Sam(Arc<Mutex<SAMRecord>>),
    Bam(Arc<Mutex<BAMRecord>>),
}
fn borrow<T>(handle: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    match handle.try_lock() {
        Ok(guard) => Ok(guard),
        Err(TryLockError::Poisoned(e)) => Ok(e.into_inner()),
        Err(TryLockError::WouldBlock) => Err(SAMWriterError::from(SAMRecordError::IllegalState(
            "Alignment is locked by another operation".into(),
        ))
        .into()),
    }
}

pub struct BAMStreamWriter<'a> {
    compressed: BlockCompressedOutputStream<'a>,
    length: Rc<Cell<i64>>,
    codec: BAMRecordCodec<'static>,
    bai: Option<BAMIndexer<'a>>,
    sbi: Option<SBIIndexWriter<Box<dyn Write + 'a>>>,
    previous: Option<(Alignment, Chunk)>,
}
impl<'a> BAMStreamWriter<'a> {
    /// Supply uncompressed sinks. Optional index sinks can be boxed borrowed
    /// writers, for example Some(Box::new(&mut index_bytes)).
    pub fn new(
        outputStream: impl Write + 'a,
        indexStream: Option<Box<dyn Write + 'a>>,
        sbiStream: Option<Box<dyn Write + 'a>>,
        sbiGranularity: i64,
        header: impl Into<Arc<SAMFileHeader>>,
    ) -> Result<Self> {
        let header = header.into();
        let length = Rc::new(Cell::new(0));
        let compressed = BlockCompressedOutputStream::new(
            CountingOutput {
                sink: outputStream,
                length: length.clone(),
            },
            None,
        )?;
        let bai = indexStream
            .map(|out| BAMIndexer::withOptions(out, &header, false))
            .transpose()?;
        let sbi = sbiStream
            .map(|out| SBIIndexWriter::withGranularity(out, sbiGranularity))
            .transpose()?;
        Ok(Self {
            compressed,
            length,
            codec: BAMRecordCodec::new(header),
            bai,
            sbi,
            previous: None,
        })
    }
    /// Flush the header as a separate group of compressed blocks.
    pub fn writeHeader(&mut self, header: &SAMFileHeader) -> Result<()> {
        BAMFileWriter::writeBinaryHeader(
            &mut BinaryCodec::fromOutputStream(&mut self.compressed),
            header,
        )?;
        self.compressed.flush()?;
        Ok(())
    }
    /// The caller can retain a clone of the handle to observe delayed BAI
    /// indexing, including updates to a coalesced chunk's end.
    pub fn writeAlignment(&mut self, alignment: Arc<Mutex<SAMRecord>>) -> Result<()> {
        self.write(Alignment::Sam(alignment))
    }
    pub fn writeOwnedAlignment(&mut self, alignment: SAMRecord) -> Result<()> {
        self.writeAlignment(Arc::new(Mutex::new(alignment)))
    }
    /// Preserve the original BAM variable block when the record is unchanged.
    pub fn writeBAMAlignment(&mut self, alignment: Arc<Mutex<BAMRecord>>) -> Result<()> {
        self.write(Alignment::Bam(alignment))
    }
    pub fn writeOwnedBAMAlignment(&mut self, alignment: BAMRecord) -> Result<()> {
        self.writeBAMAlignment(Arc::new(Mutex::new(alignment)))
    }
    fn write(&mut self, alignment: Alignment) -> Result<()> {
        self.index_previous(None)?;
        let start = self.compressed.getFilePointer();
        if let Some(index) = self.sbi.as_mut() {
            index.processRecord(start).map_err(|e| {
                if e.kind() == io::ErrorKind::InvalidInput && e.to_string() == "/ by zero" {
                    BAMStreamWriterError::Arithmetic
                } else {
                    e.into()
                }
            })?;
        }
        match &alignment {
            Alignment::Sam(handle) => self
                .codec
                .encodeTo(&mut *borrow(handle)?, &mut self.compressed)?,
            Alignment::Bam(handle) => self
                .codec
                .encodeBAMTo(&mut *borrow(handle)?, &mut self.compressed)?,
        }
        if self.bai.is_some() {
            let stop = self.compressed.getFilePointer();
            self.previous = Some((alignment, Chunk::new(start, stop)));
        }
        Ok(())
    }
    fn index_previous(&mut self, final_offset: Option<i64>) -> Result<()> {
        let (Some(index), Some((record, chunk))) = (&mut self.bai, &self.previous) else {
            return Ok(());
        };
        let chunk = match final_offset {
            Some(end) => Chunk::new(chunk.getChunkStart(), end),
            None => *chunk,
        };
        let span = SharedBAMFileSpan::fromChunk(chunk);
        let source = Arc::new(SAMFileSource::withSpan(None, Some(Arc::new(span))));
        match record {
            Alignment::Sam(handle) => {
                let mut r = borrow(handle)?;
                r.setFileSource(source);
                index.processAlignment(&r)?;
            }
            Alignment::Bam(handle) => {
                let mut r = borrow(handle)?;
                r.setFileSource(source);
                if !r.getReadUnmappedFlag()
                    && r.getAlignmentStart() != SAMRecord::NO_ALIGNMENT_START
                {
                    r.getCigar()?;
                }
                index.processAlignment(r.encodingFields())?;
            }
        }
        Ok(())
    }
    /// The data length counts an optional terminator, but the terminal
    /// virtual offset always points immediately after the last data block.
    pub fn finish(mut self, writeTerminatorBlock: bool) -> Result<()> {
        self.compressed.closeWithTerminator(writeTerminatorBlock)?;
        let terminal = self.compressed.getFilePointer();
        if let Some(index) = self.sbi.as_mut() {
            index.finish(terminal, self.length.get())?;
        }
        self.index_previous(Some(terminal))?;
        if let Some(index) = self.bai.as_mut() {
            index.finish()?;
        }
        Ok(())
    }
}
