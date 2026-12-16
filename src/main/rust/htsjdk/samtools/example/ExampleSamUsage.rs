/*
 * The MIT License
 *
 * Copyright (c) 2009 The Broad Institute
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

//! Reader configuration and read-name conversion examples.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::{
    seekablestream::SeekableStream, util::IteratorError, DefaultSAMRecordFactory,
    SAMFileWriterFactory, SamReader, SamReaderFactory, SamReaderFactoryOption,
    ValidationStringency,
};
use std::{error::Error, path::Path, sync::Arc};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Default)]
pub struct ExampleSamUsage;
impl ExampleSamUsage {
    pub const fn new() -> Self {
        Self
    }

    /// This is the extension point that deliberately throws in the example.
    pub fn myIndexSeekableStream() -> Result<Box<dyn SeekableStream>> {
        Err(IteratorError::UnsupportedOperationException(None).into())
    }

    pub fn openSamExamples(&self) -> Result<()> {
        let _reader = SamReaderFactory::makeDefault().open("/my.bam")?;
        let _configured = SamReaderFactory::make()
            .enable([SamReaderFactoryOption::DONT_MEMORY_MAP_INDEX])
            .setValidationStringency(ValidationStringency::SILENT)
            .samRecordFactory(Arc::new(*DefaultSAMRecordFactory::getInstance()))
            .open("/my.bam")?;
        // Java evaluates the unsupported index supplier before attempting
        // to open its example URL. No network access occurs.
        Self::myIndexSeekableStream()?;
        Ok(())
    }

    pub fn convertReadNamesToUpperCase(
        &self,
        input: impl AsRef<Path>,
        output: impl AsRef<Path>,
    ) -> Result<()> {
        let mut reader = SamReaderFactory::makeDefault().open(input)?;
        let header = reader
            .getFileHeader()
            .ok_or("Missing SAM header")?
            .tryClone()?;
        let mut writer = SAMFileWriterFactory::new().makeSAMOrBAMWriter(header, true, output)?;
        for record in reader.iterator()? {
            let mut record = record?;
            let name = record
                .getReadName()
                .ok_or("Missing read name")?
                .to_uppercase();
            record.setReadName(name.as_str());
            writer.addAlignment(record)?;
        }
        writer.close()?;
        reader.close()?;
        Ok(())
    }
}
