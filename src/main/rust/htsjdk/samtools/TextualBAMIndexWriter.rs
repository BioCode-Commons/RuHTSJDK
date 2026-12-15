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
    util::BlockCompressedFilePointerUtil as Pointer, BAMIndexContent, BAMIndexWriter, BAMIndexer,
    BinaryBAMIndexWriter, CachingBAMFileIndex, GenomicIndexUtil, SAMException,
};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

pub struct TextualBAMIndexWriter {
    stream: Option<BufWriter<File>>,
    count: i32,
}

fn hex(number: i64) -> String {
    if number < 0 {
        format!("-{:x}", number.unsigned_abs())
    } else {
        format!("{number:x}")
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
        let mut stream = BufWriter::new(file);
        writeln!(stream, "n_ref={nRef}").map_err(SAMException::withCause)?;
        Ok(Self {
            stream: Some(stream),
            count: 0,
        })
    }
    pub fn writeReference(
        &mut self,
        content: Option<&BAMIndexContent>,
    ) -> Result<(), SAMException> {
        let index =
            content.ok_or_else(|| SAMException::withMessage("BAMIndexContent cannot be null"))?;
        let reference = index.getReferenceSequence();
        if self.count != reference {
            return Err(SAMException::withMessage(format!(
                "Reference on content is {reference} but expecting reference {}",
                self.count
            )));
        }
        self.count = self.count.wrapping_add(1);
        if let Some(out) = self.stream.as_mut() {
            Self::write(out, index).map_err(SAMException::withCause)?;
        }
        Ok(())
    }
    fn write(out: &mut impl Write, index: &BAMIndexContent) -> io::Result<()> {
        let reference = index.getReferenceSequence();
        let count = index.getNumberOfNonNullBins();
        if count == 0 {
            writeln!(out, "Reference {reference} has n_bin=0")?;
            return writeln!(out, "Reference {reference} has n_intv=0");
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
            let summary =
                GenomicIndexUtil::getBinSummaryString(number).map_err(io::Error::other)?;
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
                    hex(chunk.getChunkStart()),
                    hex(chunk.getChunkEnd())
                )?;
            }
        }
        writeln!(
            out,
            "  Ref {reference} bin 37450 has n_chunk= {}",
            if meta.is_some() { 2 } else { 0 }
        )?;
        if let Some(stats) = meta {
            writeln!(
                out,
                "     Chunk:  start: {} end: {}",
                hex(stats.getFirstOffset()),
                hex(stats.getLastOffset())
            )?;
            writeln!(
                out,
                "     Chunk:  start: {} end: {}",
                hex(i64::from(stats.getAlignedRecordCount())),
                hex(i64::from(stats.getUnalignedRecordCount()))
            )?;
        } else {
            writeln!(out)?;
        }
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
        if let Some(out) = self.stream.as_mut() {
            let text = count
                .into()
                .map_or_else(|| "null".to_owned(), |n| n.to_string());
            writeln!(out, "No Coordinate Count={text}").map_err(SAMException::withCause)?;
        }
        Ok(())
    }
    pub fn close(&mut self) -> Result<(), SAMException> {
        if let Some(mut out) = self.stream.take() {
            out.flush().map_err(SAMException::withCause)?;
        }
        Ok(())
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
