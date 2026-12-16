//! Write CRAM containers, with optional BAI or CRAI indexing. The stream
//! header and EOF marker are explicit operations so writers can produce
//! headerless partitions as well as complete CRAM files.
#![allow(non_snake_case)]

use super::{
    cram::{
        build::{ContainerFactory, CramIO},
        common::CRAMVersion,
        r#ref::CRAMReferenceSource,
        structure::{
            CRAMEncodingStrategy as Strategy, CompressionHeaderEncodingMap as EncodingMap,
            Container, CramHeader,
        },
    },
    CRAMBAIIndexer, CRAMIndexer, SAMFileHeader, SAMRecord, ValidationStringency,
};
use std::{
    cell::RefCell,
    io::{self, Write},
    rc::Rc,
    sync::Arc,
};

type Index<'a> = Box<dyn CRAMIndexer + 'a>;
type Sink<'a> = Box<dyn Write + 'a>;

pub struct CRAMContainerStreamWriter<'a, M = ()> {
    output: Sink<'a>,
    identifier: Option<String>,
    header: Arc<SAMFileHeader>,
    factory: ContainerFactory<'a, M>,
    index: Option<Index<'a>>,
    version: CRAMVersion,
    offset: i64,
}

impl<'a> CRAMContainerStreamWriter<'a> {
    /// An index output stream selects BAI, as in the Java stream constructor.
    pub fn new(
        output: impl Write + 'a,
        index_output: Option<Sink<'a>>,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        identifier: Option<&str>,
    ) -> io::Result<Self> {
        let index = Self::bai_index(index_output, header)?;
        Self::withIndexer(output, source, header, identifier, index)
    }

    pub(super) fn bai_index(
        output: Option<Sink<'a>>,
        header: &SAMFileHeader,
    ) -> io::Result<Option<Index<'a>>> {
        output
            .map(|out| CRAMBAIIndexer::new(out, header).map(|writer| Box::new(writer) as Index<'a>))
            .transpose()
    }

    pub fn withIndexer(
        output: impl Write + 'a,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        identifier: Option<&str>,
        index: Option<Index<'a>>,
    ) -> io::Result<Self> {
        Self::withEncodingStrategy(Strategy::new(), source, header, output, index, identifier)
    }

    pub fn withEncodingStrategy(
        strategy: Strategy,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        output: impl Write + 'a,
        index: Option<Index<'a>>,
        identifier: Option<&str>,
    ) -> io::Result<Self> {
        let factory = ContainerFactory::new(header, strategy, source)?;
        Ok(Self::from_parts(
            factory,
            header,
            Box::new(output),
            index,
            identifier,
        ))
    }

    pub(super) fn owned(
        strategy: Strategy,
        source: Box<dyn CRAMReferenceSource + 'a>,
        header: &Arc<SAMFileHeader>,
        output: impl Write + 'a,
        index: Option<Index<'a>>,
        identifier: Option<&str>,
    ) -> io::Result<Self> {
        let factory = ContainerFactory::owned(header, strategy, source)?;
        Ok(Self::from_parts(
            factory,
            header,
            Box::new(output),
            index,
            identifier,
        ))
    }

    pub fn withCustomEncodingMap(
        strategy: Strategy<EncodingMap>,
        source: &'a mut dyn CRAMReferenceSource,
        header: &'a Arc<SAMFileHeader>,
        output: impl Write + 'a,
        index: Option<Index<'a>>,
        identifier: Option<&str>,
    ) -> io::Result<CRAMContainerStreamWriter<'a, EncodingMap>> {
        let factory = ContainerFactory::withCustomEncodingMap(header, strategy, source)?;
        Ok(CRAMContainerStreamWriter::from_parts(
            factory,
            header,
            Box::new(output),
            index,
            identifier,
        ))
    }
}

impl<'a, M> CRAMContainerStreamWriter<'a, M> {
    fn from_parts(
        factory: ContainerFactory<'a, M>,
        header: &Arc<SAMFileHeader>,
        output: Sink<'a>,
        index: Option<Index<'a>>,
        identifier: Option<&str>,
    ) -> Self {
        let version = factory.getEncodingStrategy().getCramVersion();
        Self {
            output,
            identifier: identifier.map(str::to_owned),
            header: header.clone(),
            factory,
            index,
            version,
            offset: 0,
        }
    }

    pub fn getEncodingStrategy(&self) -> &Strategy<M> {
        self.factory.getEncodingStrategy()
    }
    /// The CRAM version for the stream is fixed at construction time.
    pub fn getEncodingStrategyMut(&mut self) -> &mut Strategy<M> {
        self.factory.getEncodingStrategyMut()
    }

    pub fn writeAlignment(&mut self, record: Rc<RefCell<SAMRecord>>) -> io::Result<()> {
        if let Some(mut container) = self.factory.getNextContainer(record, self.offset)? {
            self.writeContainer(&mut container)?;
        }
        Ok(())
    }
    pub fn writeAlignmentOwned(&mut self, record: SAMRecord) -> io::Result<()> {
        self.writeAlignment(Rc::new(RefCell::new(record)))
    }

    pub fn writeHeader(&mut self) -> io::Result<()> {
        let header = self.header.clone();
        self.writeHeaderRecord(&header)
    }

    /// The explicit header controls only the wire header. The factory keeps
    /// using the original header for record conversion and sort order.
    pub fn writeHeaderRecord(&mut self, header: &SAMFileHeader) -> io::Result<()> {
        let cram = CramHeader::new(self.version, self.identifier.as_deref());
        self.offset = CramIO::writeCramHeader(&cram, &mut self.output)?;
        let size = Container::writeSAMFileHeaderContainer(&self.version, header, &mut self.output)?;
        self.offset = self.offset.wrapping_add(size);
        Ok(())
    }

    /// Index only after the container is serialized, when all its landmarks
    /// and offsets are known. An indexing failure leaves these bytes written.
    pub fn writeContainer(&mut self, container: &mut Container) -> io::Result<()> {
        let size = container.write(&self.version, &mut self.output)?;
        self.offset = self.offset.wrapping_add(i64::from(size));
        if let Some(index) = self.index.as_mut() {
            index.processContainer(container, ValidationStringency::SILENT)?;
        }
        Ok(())
    }

    /// Flush the record output before finishing the index. Rust Write has no
    /// close operation. Owned outputs are released on drop and borrowed ones
    /// remain under the caller's control.
    pub fn finish(&mut self, write_eof_container: bool) -> io::Result<()> {
        if let Some(mut last) = self.factory.getFinalContainer(self.offset)? {
            self.writeContainer(&mut last)?;
        }
        if write_eof_container {
            CramIO::writeCramEOF(&self.version, &mut self.output)?;
        }
        self.output.flush()?;
        if let Some(index) = self.index.as_mut() {
            index.finish()?;
        }
        Ok(())
    }
}
