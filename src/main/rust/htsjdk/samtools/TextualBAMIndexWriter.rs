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

//! Human-readable BAI summaries and conversion of an existing index.
#![allow(non_snake_case)]
use super::{
    util::BlockCompressedFilePointerUtil as Pointer, BAMIndexContent, BAMIndexMetaData,
    BAMIndexWriter, BAMIndexer, BinaryBAMIndexWriter, CachingBAMFileIndex, GenomicIndexUtil,
    SAMException,
};
use std::{
    fmt,
    fs::File,
    io::{self, Write},
    path::Path,
};

// PrintWriter(File) buffers 8192 characters above an 8192-byte encoder.
// Index reports contain only ASCII. Keep one full block behind the active
// block and publish both only on an explicit flush. Dropping an unfinished
// report must not append the pending suffix.
struct TextOutput {
    file: Option<File>,
    pending: Vec<u8>,
}
impl TextOutput {
    const BLOCK: usize = 8192;
    fn new(file: File) -> Self {
        Self {
            file: Some(file),
            pending: Vec::with_capacity(Self::BLOCK * 2 + 256),
        }
    }
    fn publish_blocks(&mut self) -> io::Result<()> {
        if self.pending.len() >= Self::BLOCK * 2 {
            let count = (self.pending.len() / Self::BLOCK - 1) * Self::BLOCK;
            if let Some(file) = self.file.as_mut() {
                // PrintWriter records an internal error flag on file write
                // failure. TextualBAMIndexWriter never reads that flag.
                let _ = file.write_all(&self.pending[..count]);
            }
            self.pending.drain(..count);
        }
        Ok(())
    }
}
impl Write for TextOutput {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.file.is_some() {
            self.pending.extend_from_slice(data);
            self.publish_blocks()?;
        }
        Ok(data.len())
    }
    fn write_fmt(&mut self, args: fmt::Arguments<'_>) -> io::Result<()> {
        if self.file.is_some() {
            self.pending.write_fmt(args)?;
            self.publish_blocks()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            // Flush and close failures are also silent in the Java text
            // report. Binary index writes must still propagate I/O failures.
            let _ = file.write_all(&self.pending);
            self.pending.clear();
            let _ = file.flush();
        }
        Ok(())
    }
}

/// Writes an HTSJDK text index report. As with Java PrintWriter, success
/// after opening the file does not guarantee delivery of all report bytes.
/// For example, a full volume may leave a truncated file without an error.
pub struct TextualBAMIndexWriter {
    stream: TextOutput,
    count: i32,
}

// Long.toString(value, 16) prints a leading minus for negative values.
struct Hex(i64);
impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 < 0 {
            f.write_str("-")?;
        }
        write!(f, "{:x}", self.0.unsigned_abs())
    }
}

impl TextualBAMIndexWriter {
    pub fn new(nRef: i32, path: impl AsRef<Path>) -> Result<Self, SAMException> {
        let path = path.as_ref();
        let file = File::create(path).map_err(|e| {
            SAMException::withMessageAndCause(
                format!("Can't find output file {}", path.display()),
                e,
            )
        })?;
        let mut stream = TextOutput::new(file);
        Self::writeHeader(&mut stream, nRef).map_err(SAMException::withCause)?;
        Ok(Self { stream, count: 0 })
    }
    pub fn writeReference(
        &mut self,
        content: Option<&BAMIndexContent>,
    ) -> Result<(), SAMException> {
        let index =
            content.ok_or_else(|| SAMException::nullPointer("BAMIndexContent cannot be null"))?;
        let reference = index.getReferenceSequence();
        if self.count != reference {
            return Err(SAMException::withMessage(format!(
                "Reference on content is {reference} but expecting reference {}",
                self.count
            )));
        }
        self.count = self.count.wrapping_add(1);
        // PrintWriter discards writes after close, but bin validation
        // and ordinal advancement still run before each discarded line.
        Self::write(&mut self.stream, index).map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidInput {
                SAMException::illegalArgument(e.to_string())
            } else {
                SAMException::withCause(e)
            }
        })
    }
    fn writeHeader(out: &mut impl Write, references: i32) -> io::Result<()> {
        writeln!(out, "n_ref={references}")
    }
    // The Java overload with no reference number is not called by writeReference.
    #[allow(dead_code, reason = "Retain the private no-argument Java overload")]
    fn writeNullContent(out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "Reference <unknown> has n_bin=0")?;
        writeln!(out, "Reference <unknown> has n_intv=0")
    }
    fn writeNullContentForReference(out: &mut impl Write, reference: i32) -> io::Result<()> {
        writeln!(out, "Reference {reference} has n_bin=0")?;
        writeln!(out, "Reference {reference} has n_intv=0")
    }
    fn writeChunkMetaData(
        out: &mut impl Write,
        reference: i32,
        meta: Option<&BAMIndexMetaData>,
    ) -> io::Result<()> {
        writeln!(
            out,
            "  Ref {reference} bin 37450 has n_chunk= {}",
            if meta.is_some() { 2 } else { 0 }
        )?;
        if let Some(stats) = meta {
            writeln!(
                out,
                "     Chunk:  start: {} end: {}",
                Hex(stats.getFirstOffset()),
                Hex(stats.getLastOffset())
            )?;
            writeln!(
                out,
                "     Chunk:  start: {} end: {}",
                Hex(i64::from(stats.getAlignedRecordCount())),
                Hex(i64::from(stats.getUnalignedRecordCount()))
            )?;
        } else {
            writeln!(out)?;
        }
        Ok(())
    }
    fn write(out: &mut impl Write, index: &BAMIndexContent) -> io::Result<()> {
        let reference = index.getReferenceSequence();
        let count = index.getNumberOfNonNullBins();
        if count == 0 {
            return Self::writeNullContentForReference(out, reference);
        }
        let meta = index.getMetaData();
        writeln!(
            out,
            "Reference {reference} has n_bin= {}",
            count.wrapping_add(i32::from(meta.is_some()))
        )?;
        for bin in index.getBins().iterator() {
            let number = bin.getBinNumber();
            if number == GenomicIndexUtil::MAX_BINS {
                break;
            }
            let chunks = bin.getChunkList();
            let summary = GenomicIndexUtil::getBinSummaryString(number)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            writeln!(
                out,
                "  Ref {reference} bin {number} ({summary}) has n_chunk= {}",
                chunks.len()
            )?;
            if chunks.is_empty() {
                writeln!(out)?;
            }
            for chunk in chunks {
                writeln!(
                    out,
                    "     Chunk: {chunk} start: {} end: {}",
                    Hex(chunk.getChunkStart()),
                    Hex(chunk.getChunkEnd())
                )?;
            }
        }
        Self::writeChunkMetaData(out, reference, meta)?;
        let Some(linear) = index.getLinearIndexOrNull() else {
            return writeln!(out, "Reference {reference} has n_intv= 0");
        };
        let start = linear.getIndexStart();
        let entries = linear.getIndexEntries();
        writeln!(
            out,
            "Reference {reference} has n_intv= {}",
            start.wrapping_add(entries.len() as i32)
        )?;
        for (k, &offset) in entries.iter().enumerate() {
            if offset != 0 {
                writeln!(
                    out,
                    "  Ref {reference} ioffset for {} is {}",
                    start.wrapping_add(k as i32),
                    Pointer::asAddressOffsetString(offset)
                )?;
            }
        }
        out.flush()
    }
    pub fn writeNoCoordinateRecordCount(
        &mut self,
        count: impl Into<Option<i64>>,
    ) -> Result<(), SAMException> {
        if self.stream.file.is_some() {
            let text = count
                .into()
                .map_or_else(|| "null".to_owned(), |n| n.to_string());
            writeln!(self.stream, "No Coordinate Count={text}").map_err(SAMException::withCause)?;
        }
        Ok(())
    }
    pub fn close(&mut self) -> Result<(), SAMException> {
        let result = self.stream.flush().map_err(SAMException::withCause);
        self.stream.file = None;
        result
    }
}

impl BAMIndexWriter for TextualBAMIndexWriter {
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

impl BAMIndexer<'_> {
    /// Convert an existing BAI into a binary copy or HTSJDK's text format.
    pub fn createAndWriteIndex(
        input: impl AsRef<Path>,
        output: impl AsRef<Path>,
        textOutput: bool,
    ) -> Result<(), SAMException> {
        let mut source = CachingBAMFileIndex::new(input, None).map_err(SAMException::withCause)?;
        let references = source
            .getNumberOfReferences()
            .map_err(SAMException::withCause)?;
        let mut writer: Box<dyn BAMIndexWriter> = if textOutput {
            Box::new(TextualBAMIndexWriter::new(references, output)?)
        } else {
            Box::new(BinaryBAMIndexWriter::fromFile(references, output)?)
        };
        let mut convert = || -> Result<(), SAMException> {
            for reference in 0..references {
                writer.writeReference(
                    source
                        .getQueryResults(reference)
                        .map_err(SAMException::withCause)?,
                )?;
            }
            writer.writeNoCoordinateRecordCount(
                source
                    .getNoCoordinateCount()
                    .map_err(SAMException::withCause)?,
            )?;
            writer.close()
        };
        convert().map_err(|e| SAMException::withMessageAndCause("Exception creating BAM index", e))
    }
}
