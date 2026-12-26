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

//! Build a splitting index by walking the on-disk BAM block lengths.
#![allow(non_snake_case)]

use super::{
    cram::io::InputStreamUtils,
    seekablestream::{SeekablePathStream, SeekableStream},
    util::{BinaryCodec, BlockCompressedInputStream, FileExtensions, RuntimeEOFException},
    BAMFileReader, BAMFileReaderError, SBIIndexWriter,
};
use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub struct BAMSBIIndexer;
impl BAMSBIIndexer {
    /// Create a sibling with the full BAM file name followed by .sbi.
    pub fn createIndex(
        bamFile: impl AsRef<Path>,
        granularity: i64,
    ) -> Result<(), BAMFileReaderError> {
        let path = bamFile.as_ref();
        let mut name = path.as_os_str().to_owned();
        name.push(FileExtensions::SBI);
        let stream = SeekablePathStream::new(path)?;
        let output = File::create(PathBuf::from(name))?;
        Self::createIndexFromStream(stream, output, granularity)
    }
    /// Consumes the seekable BAM stream and closes it after scanning. A
    /// truncated length prefix or record body ends the scan as in HTSJDK.
    pub fn createIndexFromStream(
        mut input: impl SeekableStream,
        out: impl Write,
        granularity: i64,
    ) -> Result<(), BAMFileReaderError> {
        // SAMUtils.findVirtualOffsetOfFirstRecordInBam wraps checked IO
        // failures while preserving unchecked format and stream exceptions.
        let start =
            BAMFileReader::findVirtualOffsetOfFirstRecordInStream(&mut input).map_err(|err| {
                match err {
                    BAMFileReaderError::Io(cause)
                        if BinaryCodec::read_exception_class(&cause).is_none() =>
                    {
                        io::Error::new(cause.kind(), RuntimeEOFException::withCause(cause)).into()
                    }
                    other => other,
                }
            })?;
        let length = input.length()?;
        let mut blocks = BlockCompressedInputStream::fromSeekable(input);
        let result = Self::scan(&mut blocks, out, granularity, start, length);
        let close = blocks.close();
        result?;
        Ok(close?)
    }
    fn scan(
        stream: &mut BlockCompressedInputStream<'_>,
        out: impl Write,
        granularity: i64,
        start: i64,
        length: i64,
    ) -> io::Result<()> {
        stream.seek(start)?;
        let mut writer = SBIIndexWriter::withGranularity(out, granularity)?;
        let mut size = [0; 4];
        loop {
            let position = stream.getFilePointer();
            let step = InputStreamUtils::readFullyRange(stream, &mut size, 0, 4).and_then(|()| {
                writer.processRecord(position)?;
                InputStreamUtils::skipFully(stream, i64::from(i32::from_le_bytes(size)))
            });
            match step {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    return writer.finish(position, length)
                }
                Err(e) => return Err(e),
            }
        }
    }
}
