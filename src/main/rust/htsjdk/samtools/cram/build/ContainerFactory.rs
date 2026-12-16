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
        CRAMEncodingStrategy as Strategy, CompressionHeaderEncodingMap as EncodingMap, Container,
    },
};
use super::{slice_factory::SliceStaging, CompressionHeaderFactory};
use crate::htsjdk::samtools::{SAMFileHeader, SAMRecord, SortOrder};
use std::{
    cell::RefCell,
    io::{self, ErrorKind},
    rc::Rc,
    sync::Arc,
};

pub struct ContainerFactory<'a, M = ()> {
    header: Arc<SAMFileHeader>,
    compression: CompressionHeaderFactory<M>,
    slices: SliceStaging<'a>,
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
            if sam.getHeader().is_none() {
                sam.setHeaderStrict(self.header.clone()).map_err(invalid)?;
            }
            (
                sam.getReferenceIndex().map_err(invalid)?,
                sam.getReadLength(),
            )
        };
        let updated =
            self.slices
                .update(self.current, next, self.pending.len() as i32, self.bases)?;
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

    fn make_container(&mut self, offset: i64) -> io::Result<Container> {
        if self.slices.count() == 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "must have slice entries to create a container",
            ));
        }
        let header = Rc::new(RefCell::new(
            self.compression
                .createCompressionHeader(self.slices.all_records()?, self.sorted)?,
        ));
        let slices = self.slices.slices(header.clone(), offset)?;
        let container = Container::new(header, slices, offset, self.counter)?;
        self.counter = self.counter.wrapping_add(i64::from(
            container.getContainerHeader().getNumberOfRecords(),
        ));
        Ok(container)
    }
}

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error.to_string())
}
