/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * <p/>
 * http://www.apache.org/licenses/LICENSE-2.0
 * <p/>
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 * ****************************************************************************
 */

//! Aggregate SAM records into CRAM containers. Records remain shared until a
//! slice is staged. Compression headers see every record in the container.
#![allow(non_snake_case)]

use super::super::{
    r#ref::{CRAMReferenceSource, ReferenceContext as Context},
    structure::{
        CRAMEncodingStrategy as Strategy, CompressionHeader,
        CompressionHeaderEncodingMap as EncodingMap, Container, Slice,
    },
};
use super::{
    container_job::{Common, EncodedContainer, RawSlice},
    slice_factory::SliceStaging,
    CompressionHeaderFactory,
};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{SAMFileHeader, SAMRecord, SortOrder};
use std::{
    cell::RefCell,
    io::{self, ErrorKind},
    rc::Rc,
    sync::Arc,
};

pub struct ContainerFactory<'a, M = ()> {
    header: Arc<SAMFileHeader>,
    pub(super) compression: CompressionHeaderFactory<M>,
    pub(super) slices: SliceStaging<'a>,
    sorted: bool,
    pending: Vec<Rc<RefCell<SAMRecord>>>,
    counter: i64,
    bases: i64,
    current: i32,
}

impl<'a> ContainerFactory<'a> {
    pub fn new(
        header: &'a Arc<SAMFileHeader>,
        strategy: Strategy,
        source: &'a mut dyn CRAMReferenceSource,
    ) -> io::Result<Self> {
        Ok(Self::from_parts(
            header,
            CompressionHeaderFactory::new(strategy)?,
            source,
        ))
    }

    pub fn withCustomEncodingMap(
        header: &'a Arc<SAMFileHeader>,
        strategy: Strategy<EncodingMap>,
        source: &'a mut dyn CRAMReferenceSource,
    ) -> io::Result<ContainerFactory<'a, EncodingMap>> {
        Ok(ContainerFactory::from_parts(
            header,
            CompressionHeaderFactory::withCustomEncodingMap(strategy)?,
            source,
        ))
    }

    pub(crate) fn owned(
        header: &Arc<SAMFileHeader>,
        strategy: Strategy,
        source: Box<dyn CRAMReferenceSource + 'a>,
    ) -> io::Result<Self> {
        let compression = CompressionHeaderFactory::new(strategy)?;
        let slices = SliceStaging::owned(compression.getEncodingStrategy(), source, header);
        Ok(Self::from_staging(header, compression, slices))
    }
}

impl<'a, M> ContainerFactory<'a, M> {
    fn from_parts(
        header: &'a Arc<SAMFileHeader>,
        compression: CompressionHeaderFactory<M>,
        source: &'a mut dyn CRAMReferenceSource,
    ) -> Self {
        let slices = SliceStaging::new(compression.getEncodingStrategy(), source, header, 0);
        Self::from_staging(header, compression, slices)
    }
    fn from_staging(
        header: &Arc<SAMFileHeader>,
        compression: CompressionHeaderFactory<M>,
        slices: SliceStaging<'a>,
    ) -> Self {
        let sorted = header.getSortOrder() == SortOrder::coordinate;
        Self {
            header: header.clone(),
            compression,
            slices,
            sorted,
            pending: Vec::new(),
            counter: 0,
            bases: 0,
            current: Context::UNINITIALIZED_REFERENCE_ID,
        }
    }

    pub fn getEncodingStrategy(&self) -> &Strategy<M> {
        self.compression.getEncodingStrategy()
    }
    pub fn getEncodingStrategyMut(&mut self) -> &mut Strategy<M> {
        self.compression.getEncodingStrategyMut()
    }

    /// Keep a shared record handle until slice conversion, as in HTSJDK. This
    /// permits inspection of the assigned header and subsequent record edits.
    pub fn getNextContainer(
        &mut self,
        record: Rc<RefCell<SAMRecord>>,
        offset: i64,
    ) -> io::Result<Option<Container>> {
        let (next, length) = {
            let mut sam = record
                .try_borrow_mut()
                .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
            self.arrive(&mut sam)?
        };
        let first = self.slices.count() == 0;
        let count = self.pending.len() as i32;
        let updated = self
            .slices
            .update(self.current, next, count, self.bases, first)?;
        let mut output = None;
        if updated == Context::UNINITIALIZED_REFERENCE_ID {
            self.stage_pending()?;
            self.bases = 0;
            if self.shouldEmitContainer(self.current, next, self.slices.count()) {
                output = Some(self.make_container(offset)?);
            }
            self.current = next;
        } else {
            self.current = updated;
        }
        self.pending.push(record);
        self.bases = self.bases.wrapping_add(i64::from(length));
        Ok(output)
    }

    /// The number of its reference and its length.
    pub(super) fn arrive(&self, sam: &mut SAMRecord) -> io::Result<(i32, i32)> {
        if sam.getHeader().is_none() {
            sam.setHeaderStrict(self.header.clone()).map_err(invalid)?;
        }
        Ok((
            sam.getReferenceIndex().map_err(invalid)?,
            sam.getReadLength(),
        ))
    }

    /// Move a record into the factory when the caller needs no further access.
    pub fn getNextContainerOwned(
        &mut self,
        record: SAMRecord,
        offset: i64,
    ) -> io::Result<Option<Container>> {
        self.getNextContainer(Rc::new(RefCell::new(record)), offset)
    }

    pub fn getFinalContainer(&mut self, offset: i64) -> io::Result<Option<Container>> {
        if !self.pending.is_empty() {
            self.stage_pending()?;
        }
        let output = if self.slices.count() != 0 {
            Some(self.make_container(offset)?)
        } else {
            None
        };
        // The Java final flush resets only the reference context. If a caller
        // reuses the factory, the last partial slice still contributes bases.
        self.current = Context::UNINITIALIZED_REFERENCE_ID;
        Ok(output)
    }

    pub fn shouldEmitContainer(&self, current: i32, next: i32, entries: i32) -> bool {
        entries >= self.getEncodingStrategy().getSlicesPerContainer()
            || current == Context::MULTIPLE_REFERENCE_ID
            || current != next
    }

    fn stage_pending(&mut self) -> io::Result<()> {
        self.slices.add_entry(
            self.current,
            self.compression.getEncodingStrategy(),
            self.pending.iter().map(|r| {
                r.try_borrow()
                    .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))
            }),
        )?;
        self.pending.clear();
        Ok(())
    }

    pub(super) fn make_container(&mut self, offset: i64) -> io::Result<Container> {
        if self.slices.count() == 0 {
            return Err(thrown::argument(
                ErrorKind::InvalidInput,
                "must have slice entries to create a container",
            ));
        }
        let header = Rc::new(RefCell::new(
            self.compression
                .createCompressionHeader(self.slices.all_records()?, self.sorted)?,
        ));
        let slices = self.slices.slices(header.clone(), offset)?;
        self.new_container(header, slices, offset)
    }

    fn new_container(
        &mut self,
        header: Rc<RefCell<CompressionHeader>>,
        slices: Vec<Slice>,
        offset: i64,
    ) -> io::Result<Container> {
        let container = Container::new(header, slices, offset, self.counter)?;
        self.counter = self.counter.wrapping_add(i64::from(
            container.getContainerHeader().getNumberOfRecords(),
        ));
        Ok(container)
    }

    pub(super) fn sequence_length(&self, reference: i32) -> Option<i32> {
        let sequence = self
            .header
            .getSequenceDictionary()
            .getSequenceByIndex(reference);
        sequence.map(|sequence| sequence.getSequenceLength())
    }
    pub(super) fn common(&self) -> Common {
        Common {
            header: self.compression.writer_header(self.sorted),
            groups: self.slices.groups(),
        }
    }

    // Equivalence: EQH-CRAM-POOL
    /// The container that `make_container` makes from the records of a job.
    pub(super) fn assemble(
        &mut self,
        container: EncodedContainer,
        offset: i64,
    ) -> io::Result<Container> {
        let (header, parts) = self.compression.adopt(container, self.sorted)?;
        let header = Rc::new(RefCell::new(header));
        let slices = parts.into_iter().map(|(outline, blocks)| {
            Slice::fromOutline(outline, header.clone(), blocks, offset, 0)
        });
        let slices = slices.collect();
        self.new_container(header, slices, offset)
    }

    /// Convert the records of complete slices. After an error those of its slice are pending.
    pub(super) fn stage(&mut self, slices: Vec<RawSlice>) -> io::Result<()> {
        for slice in slices {
            self.current = slice.context;
            let records = slice.into_records();
            self.pending = records.map(RefCell::new).map(Rc::new).collect();
            self.stage_pending()?;
        }
        Ok(())
    }

    /// The state after a container that could not be written, with the record behind it.
    pub(crate) fn restart(&mut self, next: Option<SAMRecord>) {
        let (mut current, mut bases) = (Context::UNINITIALIZED_REFERENCE_ID, 0);
        if let Some(record) = &next {
            current = record.getReferenceIndex().unwrap_or(current);
            bases = i64::from(record.getReadLength());
        }
        let pending = next.into_iter().map(RefCell::new).map(Rc::new).collect();
        self.resume(pending, current, bases);
    }

    /// Continue with the records of a slice that is not complete.
    pub(super) fn resume(
        &mut self,
        pending: Vec<Rc<RefCell<SAMRecord>>>,
        current: i32,
        bases: i64,
    ) {
        self.pending = pending;
        self.current = current;
        self.bases = bases;
    }
    /// The arguments of `resume`.
    pub(super) fn suspend(&mut self) -> (Vec<Rc<RefCell<SAMRecord>>>, i32, i64) {
        (std::mem::take(&mut self.pending), self.current, self.bases)
    }
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
