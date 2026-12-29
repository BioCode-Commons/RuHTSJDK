/*******************************************************************************
 * Copyright 2013 EMBL-EBI
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *   http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 ******************************************************************************/

//! A SAMFileWriter backed by CRAM containers. SAMFileWriterImpl supplies the
//! same sorting, spill handling, strict header binding and close lifecycle as
//! the other SAM writers.
#![allow(non_snake_case)]
use super::{
    cram::{
        r#ref::CRAMReferenceSource,
        structure::{
            CRAMEncodingStrategy as Strategy, CompressionHeaderEncodingMap as EncodingMap,
        },
    },
    util::{BufferedLineReader, ProgressLoggerInterface},
    CRAMContainerStreamWriter as Stream, SAMAttributeError, SAMException, SAMFileHeader,
    SAMFileWriter, SAMFileWriterImpl, SAMRecord, SAMRecordError, SAMTextHeaderCodec,
    SAMWriterError, SAMWriterSink,
};
use std::{
    cell::RefCell,
    io::{self, Write},
    ops::{Deref, DerefMut},
    rc::Rc,
    sync::Arc,
};

type Result<T> = std::result::Result<T, SAMWriterError>;
type Output<'a> = Box<dyn Write + 'a>;

pub struct CRAMOutput<'a, M = ()> {
    stream: Stream<'a, M>,
    header: Arc<SAMFileHeader>,
    filename: Option<String>,
}

pub struct CRAMFileWriter<'a, M = ()> {
    writer: SAMFileWriterImpl<CRAMOutput<'a, M>>,
}

fn writer_error(error: io::Error) -> SAMWriterError {
    if let Some(e) = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<SAMRecordError>())
    {
        return e.clone().into();
    }
    let named = error.get_ref().and_then(|e| e.downcast_ref());
    if named.is_some_and(|e: &SAMException| e.getClassName() != SAMException::new().getClassName())
    {
        error.into()
    } else if named.is_some() || error.kind() == io::ErrorKind::InvalidData {
        SAMRecordError::from(SAMAttributeError::Sam(error.to_string())).into()
    } else if error.kind() == io::ErrorKind::InvalidInput {
        SAMRecordError::IllegalArgument(error.to_string()).into()
    } else {
        error.into()
    }
}

impl<'a, M> Deref for CRAMFileWriter<'a, M> {
    type Target = SAMFileWriterImpl<CRAMOutput<'a, M>>;
    fn deref(&self) -> &Self::Target {
        &self.writer
    }
}
impl<M> DerefMut for CRAMFileWriter<'_, M> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.writer
    }
}

impl<'a> CRAMFileWriter<'a> {
    pub fn new(
        output: impl Write + 'a,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        filename: Option<&str>,
    ) -> Result<Self> {
        Self::withIndex(output, None, source, header, filename)
    }
    pub fn withIndex(
        output: impl Write + 'a,
        index: Option<Output<'a>>,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        filename: Option<&str>,
    ) -> Result<Self> {
        Self::withPresorted(output, index, true, source, header, filename)
    }
    pub fn withPresorted(
        output: impl Write + 'a,
        index: Option<Output<'a>>,
        presorted: bool,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        filename: Option<&str>,
    ) -> Result<Self> {
        Self::withEncodingStrategy(
            Strategy::new(),
            output,
            index,
            presorted,
            source,
            header,
            filename,
        )
    }
    pub fn withEncodingStrategy(
        strategy: Strategy,
        output: impl Write + 'a,
        index: Option<Output<'a>>,
        presorted: bool,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        filename: Option<&str>,
    ) -> Result<Self> {
        let index = Stream::bai_index(index, header).map_err(writer_error)?;
        let stream =
            Stream::withEncodingStrategy(strategy, source, header, output, index, filename)
                .map_err(writer_error)?;
        Self::install(stream, presorted, header, filename)
    }

    /// Own the source and shared header so the writer may outlive its
    /// factory. Borrowed output and index streams still bound its lifetime.
    pub fn withOwnedEncodingStrategy(
        strategy: Strategy,
        output: impl Write + 'a,
        index: Option<Output<'a>>,
        presorted: bool,
        source: Box<dyn CRAMReferenceSource + 'a>,
        header: Arc<SAMFileHeader>,
        filename: Option<&str>,
    ) -> Result<Self> {
        let index = Stream::bai_index(index, &header).map_err(writer_error)?;
        let stream = Stream::owned(strategy, source, &header, output, index, filename)
            .map_err(writer_error)?;
        Self::install(stream, presorted, &header, filename)
    }

    pub fn withCustomEncodingMap(
        strategy: Strategy<EncodingMap>,
        output: impl Write + 'a,
        index: Option<Output<'a>>,
        presorted: bool,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        filename: Option<&str>,
    ) -> Result<CRAMFileWriter<'a, EncodingMap>> {
        let index = Stream::bai_index(index, header).map_err(writer_error)?;
        let stream =
            Stream::withCustomEncodingMap(strategy, source, header, output, index, filename)
                .map_err(writer_error)?;
        CRAMFileWriter::install(stream, presorted, header, filename)
    }

    /// Preserve the original validation order for callers with optional inputs.
    pub fn fromNullable(
        strategy: Strategy,
        output: Option<Output<'a>>,
        index: Option<Output<'a>>,
        presorted: bool,
        source: Option<&'a mut dyn CRAMReferenceSource>,
        header: Option<&'a Arc<SAMFileHeader>>,
        filename: Option<&str>,
    ) -> Result<Self> {
        let output = output.ok_or_else(|| {
            SAMRecordError::IllegalArgument("CRAMWriter output stream can not be null.".into())
        })?;
        let source = source.ok_or_else(|| {
            SAMRecordError::IllegalArgument("A reference is required for CRAM writers".into())
        })?;
        let header = header.ok_or_else(|| {
            SAMRecordError::IllegalArgument(
                "A valid SAMFileHeader is required for CRAM writers".into(),
            )
        })?;
        Self::withEncodingStrategy(strategy, output, index, presorted, source, header, filename)
    }
}

impl<'a, M> CRAMFileWriter<'a, M> {
    fn install(
        stream: Stream<'a, M>,
        presorted: bool,
        header: &Arc<SAMFileHeader>,
        filename: Option<&str>,
    ) -> Result<Self> {
        let order = header.getSortOrder();
        // The Java superclass writes SO into the supplied header. Retain the
        // original shared header whenever that write would be a no-op.
        let submitted = if header.getAttribute(SAMFileHeader::SORT_ORDER_TAG) == Some(order.name())
        {
            header.clone()
        } else {
            let mut copy = header.tryClone()?;
            copy.setSortOrder(order);
            Arc::new(copy)
        };
        let mut writer = SAMFileWriterImpl::withSink(CRAMOutput {
            stream,
            header: submitted.clone(),
            filename: filename.map(str::to_owned),
        });
        writer.setSortOrder(order, presorted)?;
        writer.setSharedHeader(submitted)?;
        Ok(Self { writer })
    }
}

impl<M> SAMWriterSink for CRAMOutput<'_, M> {
    fn writeAlignment(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        self.stream
            .writeAlignmentOwned(alignment.clone())
            .map_err(writer_error)
    }
    fn write_consumed(&mut self, alignment: &mut SAMRecord) -> Result<()> {
        let record = std::mem::replace(alignment, SAMRecord::new(None));
        self.stream
            .writeAlignmentOwned(record)
            .map_err(writer_error)
    }
    fn settle(&mut self) -> Result<()> {
        self.stream.settle().map_err(writer_error)
    }
    fn write_shared(&mut self, alignment: &Rc<RefCell<SAMRecord>>) -> Result<()> {
        self.stream
            .writeAlignment(alignment.clone())
            .map_err(writer_error)
    }
    fn writeHeader(&mut self, text: &str) -> Result<()> {
        let header = SAMTextHeaderCodec::new().decode(
            &mut BufferedLineReader::fromString(text),
            self.filename.as_deref(),
        )?;
        self.writeHeaderRecord(&header)
    }
    fn writeHeaderRecord(&mut self, header: &SAMFileHeader) -> Result<()> {
        if !header.equals(&self.header) {
            return Err(SAMRecordError::IllegalArgument(
                "Attempt to write a differetn file header than was previously provided".into(),
            )
            .into());
        }
        self.stream
            .writeHeaderRecord(&self.header)
            .map_err(writer_error)
    }
    fn finish(&mut self) -> Result<()> {
        self.stream.finish(true).map_err(writer_error)
    }
    fn getFilename(&self) -> Option<&str> {
        self.filename.as_deref()
    }
}

impl<M> SAMFileWriter for CRAMFileWriter<'_, M> {
    fn addAlignment(&mut self, record: SAMRecord) -> Result<()> {
        self.writer.addAlignment(record)
    }
    fn addAlignmentShared(&mut self, record: &Rc<RefCell<SAMRecord>>) -> Result<()> {
        self.writer.add_shared(record)
    }
    fn getFileHeader(&self) -> Option<&SAMFileHeader> {
        self.writer.getFileHeader()
    }
    fn setProgressLogger(&mut self, progress: Option<Box<dyn ProgressLoggerInterface + Send>>) {
        self.writer.setProgressLogger(progress);
    }
    fn setSortOrderChecking(&mut self, check: bool) -> Result<()> {
        self.writer.setSortOrderChecking(check)
    }
    fn settle(&mut self) -> Result<()> {
        self.writer.settle()
    }
    fn close(&mut self) -> Result<()> {
        self.writer.close()
    }
}
