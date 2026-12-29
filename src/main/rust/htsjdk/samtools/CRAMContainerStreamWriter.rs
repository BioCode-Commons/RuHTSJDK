//! Write CRAM containers, with optional BAI or CRAI indexing. The stream
//! header and EOF marker are explicit operations so writers can produce
//! headerless partitions as well as complete CRAM files.
#![allow(non_snake_case)]

use super::{
    cram::{
        build::{Added, ContainerFactory, ContainerPool, CramIO, Incoming},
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
    /// Makes the containers, unless the compressors belong to the caller.
    pool: Option<ContainerPool>,
    /// An error of the pool while no call could return it.
    late: Option<io::Error>,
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
        let pool = ContainerPool::new(&factory, index.is_some());
        let mut writer = Self::from_parts(factory, header, Box::new(output), index, identifier);
        writer.pool = pool;
        Ok(writer)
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
        let pool = ContainerPool::new(&factory, index.is_some());
        let mut writer = Self::from_parts(factory, header, Box::new(output), index, identifier);
        writer.pool = pool;
        Ok(writer)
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
            pool: None,
            late: None,
        }
    }

    pub fn getEncodingStrategy(&self) -> &Strategy<M> {
        self.factory.getEncodingStrategy()
    }
    /// The CRAM version for the stream is fixed at construction time.
    /// New settings are for the records from here on, so the factory makes the containers now.
    pub fn getEncodingStrategyMut(&mut self) -> &mut Strategy<M> {
        let left = match self.pool.as_ref().is_some_and(|pool| !pool.in_factory) {
            true => self.hand_over(),
            false => Ok(()),
        };
        self.pool = None;
        self.late = self.late.take().or(left.err());
        self.factory.getEncodingStrategyMut()
    }

    pub fn writeAlignment(&mut self, record: Rc<RefCell<SAMRecord>>) -> io::Result<()> {
        self.write_record(Incoming::Shared(record))
    }
    pub fn writeAlignmentOwned(&mut self, record: SAMRecord) -> io::Result<()> {
        self.write_record(Incoming::Owned(record))
    }

    // Equivalence: EQH-CRAM-POOL
    fn write_record(&mut self, mut record: Incoming) -> io::Result<()> {
        if let Some(error) = self.late.take() {
            return Err(error);
        }
        if let Some(pool) = self.pool.as_mut().filter(|pool| !pool.in_factory) {
            match pool.add(&mut self.factory, record) {
                Added::Done => return self.write_finished(false),
                Added::HandOver => return self.hand_over(),
                Added::HandOverBefore(this) => record = *this,
            }
            self.hand_over()?;
        }
        let container = match &mut self.pool {
            Some(pool) => pool.pass(&mut self.factory, record, self.offset)?,
            None => {
                let record = record.into_shared();
                self.factory.getNextContainer(record, self.offset)?
            }
        };
        if let Some(mut container) = container {
            let written = self.append(&mut container);
            if written.is_err() {
                self.pool = None;
            }
            written?;
            if let Some(pool) = &mut self.pool {
                pool.take_over(&mut self.factory)?;
            }
        }
        Ok(())
    }

    /// From here to the end of its container the factory gets the records itself.
    fn hand_over(&mut self) -> io::Result<()> {
        self.write_finished(true)?;
        match &mut self.pool {
            Some(pool) => pool.hand_over(&mut self.factory),
            None => Ok(()),
        }
    }

    // Equivalence: EQH-CRAM-POOL
    /// Write containers that the pool has finished. Wait for those that are too many, or for all.
    /// After an error the pool is of no use, and the factory goes on as if it had made them.
    fn write_finished(&mut self, all: bool) -> io::Result<()> {
        while let Some(pool) = self.pool.as_mut().filter(|pool| pool.has_container(all)) {
            let (mut container, next) = match pool.take(&mut self.factory, self.offset) {
                Ok(taken) => taken,
                Err(error) => {
                    self.pool = None;
                    return Err(error);
                }
            };
            if let Err(error) = self.append(&mut container) {
                self.pool = None;
                self.factory.restart(next);
                return Err(error);
            }
        }
        if let Some(pool) = &mut self.pool {
            pool.print_messages();
        }
        Ok(())
    }

    /// Write every container that is complete.
    pub(super) fn settle(&mut self) -> io::Result<()> {
        self.write_finished(true)
    }

    #[cfg(test)]
    pub(super) fn has_pool(&self) -> bool {
        self.pool.is_some()
    }
    #[cfg(test)]
    pub(super) fn with_habits(mut self, habits: super::cram::build::Habits) -> Self {
        if let Some(pool) = &mut self.pool {
            pool.habits = habits;
        }
        self
    }
    #[cfg(test)]
    pub(super) fn without_pool(mut self) -> Self {
        self.pool = None;
        self
    }

    /// Write what the pool has. The factory has the rest.
    fn leave_pool(&mut self) -> io::Result<()> {
        if let Some(pool) = self.pool.as_mut().filter(|pool| !pool.in_factory) {
            if pool.finish(&mut self.factory) {
                self.write_finished(true)?;
            } else {
                self.hand_over()?;
            }
        }
        self.pool = None;
        Ok(())
    }

    pub fn writeHeader(&mut self) -> io::Result<()> {
        let header = self.header.clone();
        self.writeHeaderRecord(&header)
    }

    /// The explicit header controls only the wire header. The factory keeps
    /// using the original header for record conversion and sort order.
    pub fn writeHeaderRecord(&mut self, header: &SAMFileHeader) -> io::Result<()> {
        self.settle()?;
        let cram = CramHeader::new(self.version, self.identifier.as_deref());
        self.offset = CramIO::writeCramHeader(&cram, &mut self.output)?;
        let size = Container::writeSAMFileHeaderContainer(&self.version, header, &mut self.output)?;
        self.offset = self.offset.wrapping_add(size);
        Ok(())
    }

    /// Index only after the container is serialized, when all its landmarks
    /// and offsets are known. An indexing failure leaves these bytes written.
    pub fn writeContainer(&mut self, container: &mut Container) -> io::Result<()> {
        self.settle()?;
        self.append(container)
    }
    fn append(&mut self, container: &mut Container) -> io::Result<()> {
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
        if let Some(error) = self.late.take() {
            return Err(error);
        }
        self.leave_pool()?;
        if let Some(mut last) = self.factory.getFinalContainer(self.offset)? {
            self.append(&mut last)?;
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

/// A writer that is given up leaves the containers that were complete.
impl<M> Drop for CRAMContainerStreamWriter<'_, M> {
    // Equivalence: EQH-CRAM-POOL
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = self.settle();
        }
    }
}
