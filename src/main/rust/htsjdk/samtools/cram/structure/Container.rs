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

//! CRAM data containers and the special SAM header container. Reading a
//! container loads compressed slices without restoring individual records.
#![allow(non_snake_case)]

use super::{
    block::Block, AlignmentContext, CompressionHeader, CompressorCache, ContainerHeader, Slice,
};
use crate::htsjdk::samtools::{
    cram::{
        build::{CRAMReferenceRegion, CramIO},
        common::{CRAMVersion, CramVersions},
        io::{CramInput, InputStreamUtils},
        r#ref::ReferenceContext,
        BAIEntry, CRAIEntry, CRAMException,
    },
    util::{BufferedLineReader, RuntimeEOFException},
    SAMFileHeader, SAMRecord, SAMTextHeaderCodec, ValidationStringency,
};
use std::{
    cell::{Ref, RefCell, RefMut},
    fmt,
    io::{self, ErrorKind, Write},
    rc::Rc,
    sync::Arc,
};

type Header = Rc<RefCell<CompressionHeader>>;

pub struct Container {
    header: ContainerHeader,
    compression: Option<Header>,
    slices: Vec<Slice>,
    offset: i64,
}

fn cram(error: CRAMException) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}

impl Container {
    /// Combine slices that share an encoding header. Landmarks are assigned
    /// once the size of each serialized slice is known.
    pub fn new(
        compression: Header,
        slices: Vec<Slice>,
        offset: i64,
        counter: i64,
    ) -> io::Result<Self> {
        let alignment = Self::getDerivedAlignmentContext(
            &slices,
            Self::getDerivedReferenceContextFromSlices(&slices)?,
        )?;
        let (mut blocks, mut records, mut bases) = (0i32, 0i32, 0i32);
        for slice in &slices {
            blocks = blocks.wrapping_add(slice.getNumberOfBlocks());
            records = records.wrapping_add(slice.getNumberOfRecords());
            // The Java accumulator is an int even though getBaseCount returns long.
            bases = bases.wrapping_add(slice.getBaseCount() as i32);
        }
        let container = Self {
            header: ContainerHeader::partial(alignment, blocks, records, counter, bases),
            compression: Some(compression),
            slices,
            offset,
        };
        container.checkSliceReferenceContexts(
            container
                .getAlignmentContext()
                .getReferenceContext()
                .getReferenceContextID(),
        )?;
        Ok(container)
    }

    /// Header-only view used by readers that locate container boundaries.
    pub fn fromContainerHeader(header: ContainerHeader, offset: i64) -> Self {
        Self {
            header,
            compression: None,
            slices: Vec::new(),
            offset,
        }
    }

    pub fn fromInputStream(
        version: &CRAMVersion,
        input: &mut (impl CramInput + ?Sized),
        offset: i64,
    ) -> io::Result<Self> {
        let header = ContainerHeader::fromInputStream(version, input)?;
        if header.isEOF() {
            // HTSJDK issues one read and accepts a short EOF payload.
            let size = header.getContainerBlocksByteSize();
            let mut bytes = vec![0; size as usize];
            input
                .read_range(&mut bytes, 0, size)
                .map_err(|e| io::Error::new(e.kind(), "Malformed CRAM EOF block"))?;
            return Ok(Self::fromContainerHeader(header, offset));
        }
        let compression = Rc::new(RefCell::new(CompressionHeader::fromInputStream(
            version, input,
        )?));
        let mut slices = Vec::new();
        for _ in header.getLandmarks() {
            slices.push(Slice::fromInputStream(
                version,
                compression.clone(),
                input,
                offset,
            )?);
        }
        let mut container = Self {
            header,
            compression: Some(compression),
            slices,
            offset,
        };
        container.distributeIndexingParametersToSlices();
        container.checkSliceReferenceContexts(
            container
                .getAlignmentContext()
                .getReferenceContext()
                .getReferenceContextID(),
        )?;
        Ok(container)
    }

    pub fn write(
        &mut self,
        version: &CRAMVersion,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<i32> {
        let mut data = Vec::new();
        let compression = self.compression.as_ref().ok_or_else(|| io::Error::new(
            ErrorKind::InvalidInput,
            "Cannot invoke \"htsjdk.samtools.cram.structure.CompressionHeader.write(htsjdk.samtools.cram.common.CRAMVersion, java.io.OutputStream)\" because the return value of \"htsjdk.samtools.cram.structure.Container.getCompressionHeader()\" is null",
        ))?;
        compression
            .try_borrow()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?
            .write(version, &mut data)?;
        let mut landmarks = Vec::with_capacity(self.slices.len());
        for slice in &mut self.slices {
            landmarks.push(data.len() as i32);
            slice.write(version, &mut data)?;
        }
        self.header.setLandmarks(landmarks);
        self.header.setContainerBlocksByteSize(data.len() as i32);
        self.distributeIndexingParametersToSlices();
        let size = self.header.write(version, output)?;
        output.write_all(&data)?;
        Ok(size.wrapping_add(self.header.getContainerBlocksByteSize()))
    }

    pub fn readSAMFileHeaderContainer(
        version: &CRAMVersion,
        input: &mut (impl CramInput + ?Sized),
        id: Option<&str>,
    ) -> io::Result<SAMFileHeader> {
        let header = ContainerHeader::fromInputStream(version, input)?;
        let block = if version.compatibleWith(&CramVersions::CRAM_v3) {
            // Consume all padding before decoding the first block. Grow in
            // steps so a truncated container cannot force a huge allocation.
            let size = header.getContainerBlocksByteSize();
            if size < 0 {
                return Err(io::Error::new(ErrorKind::InvalidInput, size.to_string()));
            }
            let mut data = Vec::new();
            let mut off = 0;
            while off < size {
                let n = (size - off).min(1024 * 1024);
                data.resize((off + n) as usize, 0);
                InputStreamUtils::readFullyRange(input, &mut data, off, n).map_err(|e| {
                    if e.kind() == ErrorKind::UnexpectedEof && e.get_ref().is_none() {
                        io::Error::new(ErrorKind::UnexpectedEof, RuntimeEOFException::new())
                    } else {
                        e
                    }
                })?;
                off += n;
            }
            Block::read(version, &mut data.as_slice())?
        } else {
            // Some CRAM 2.1 headers understate the size by two or four bytes.
            Block::read(version, input)?
        };
        let data = block.getUncompressedContent(&mut CompressorCache::new())?;
        // ByteArrayInputStream.read returns -1 beyond the end. Its low byte
        // participates in the signed little-endian length calculation.
        let mut prefix = [0xff; 4];
        let present = data.len().min(4);
        prefix[..present].copy_from_slice(&data[..present]);
        let length = i32::from_le_bytes(prefix);
        if length < 0 {
            return Err(io::Error::new(ErrorKind::InvalidInput, length.to_string()));
        }
        let text = data
            .get(4..4 + length as usize)
            .ok_or_else(|| io::Error::new(ErrorKind::UnexpectedEof, "java.io.EOFException"))?;
        SAMTextHeaderCodec::new()
            .decode(&mut BufferedLineReader::new(text), id)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))
    }

    pub fn writeSAMFileHeaderContainer(
        version: &CRAMVersion,
        header: &SAMFileHeader,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<i64> {
        let block = Block::createGZIPFileHeaderBlock(CramIO::samHeaderToByteArray(header)?)?;
        let mut data = Vec::new();
        block.write(version, &mut data)?;
        let container = ContainerHeader::makeSAMFileHeaderContainer(data.len() as i32);
        let size = container.write(version, output)?;
        output.write_all(&data)?;
        Ok(i64::from(
            size.wrapping_add(container.getContainerBlocksByteSize()),
        ))
    }

    pub fn getSAMRecords(
        &self,
        stringency: ValidationStringency,
        region: &mut CRAMReferenceRegion<'_>,
        cache: &mut CompressorCache,
        header: Arc<SAMFileHeader>,
    ) -> io::Result<Vec<SAMRecord>> {
        let count = self.header.getNumberOfRecords();
        if count < 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("Illegal Capacity: {count}"),
            ));
        }
        // A default 10,000-record slice should not have to relocate its
        // SAM records at element 8193. Keep larger header counts bounded.
        let mut records = Vec::with_capacity(count.min(10_000) as usize);
        for slice in &self.slices {
            let mut group = slice.deserializeCRAMRecords(cache, stringency)?;
            slice.normalizeCRAMRecords(&mut group, region)?;
            for rec in group {
                let mut record = rec
                    .toSAMRecord(header.clone())
                    .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
                record.setValidationStringency(stringency);
                records.push(record);
            }
        }
        Ok(records)
    }
    pub fn getContainerHeader(&self) -> &ContainerHeader {
        &self.header
    }
    pub fn getContainerHeaderMut(&mut self) -> &mut ContainerHeader {
        &mut self.header
    }
    pub fn getCompressionHeader(&self) -> Option<Ref<'_, CompressionHeader>> {
        self.compression.as_ref().map(|h| h.borrow())
    }
    pub fn getCompressionHeaderMut(&self) -> Option<RefMut<'_, CompressionHeader>> {
        self.compression.as_ref().map(|h| h.borrow_mut())
    }
    pub fn sharedCompressionHeader(&self) -> Option<Header> {
        self.compression.clone()
    }
    pub fn getAlignmentContext(&self) -> AlignmentContext {
        *self.header.getAlignmentContext()
    }
    pub fn getContainerByteOffset(&self) -> i64 {
        self.offset
    }
    pub fn getSlices(&self) -> &[Slice] {
        &self.slices
    }
    pub fn getSlicesMut(&mut self) -> &mut Vec<Slice> {
        &mut self.slices
    }
    pub fn isEOF(&self) -> bool {
        self.header.isEOF() && self.slices.is_empty()
    }

    pub fn getCRAIEntries(&self, cache: &mut CompressorCache) -> io::Result<Vec<CRAIEntry>> {
        let mut entries = Vec::new();
        for slice in &self.slices {
            entries.extend(slice.getCRAIEntries(cache)?);
        }
        entries.sort_by(|a, b| a.compareTo(b).cmp(&0));
        Ok(entries)
    }

    pub fn getBAIEntries(&self, cache: &mut CompressorCache) -> io::Result<Vec<BAIEntry>> {
        let mut entries = Vec::new();
        for slice in &self.slices {
            entries.extend(slice.getBAIEntries(cache)?);
        }
        entries.sort_by(|a, b| a.compareTo(b).cmp(&0));
        Ok(entries)
    }

    fn distributeIndexingParametersToSlices(&mut self) {
        let offsets = self.header.getLandmarks();
        let end = self.header.getContainerBlocksByteSize();
        for (i, slice) in self.slices.iter_mut().enumerate() {
            let start = offsets[i];
            let next = offsets.get(i + 1).copied().unwrap_or(end);
            slice.setLandmarkIndex(i as i32);
            slice.setByteOffsetOfSliceHeaderBlock(start);
            slice.setByteSizeOfSliceBlocks(next.wrapping_sub(start));
        }
    }

    fn checkSliceReferenceContexts(&self, actualReferenceContextID: i32) -> io::Result<()> {
        if actualReferenceContextID == ReferenceContext::MULTIPLE_REFERENCE_ID {
            for slice in &self.slices {
                let reference = slice.getAlignmentContext().getReferenceContext();
                if !reference.isMultiRef() {
                    return Err(cram(CRAMException::withMessage(format!(
                        "Found slice with reference context ({}). Multi-reference container can only contain multi-ref slices.",
                        reference.getReferenceContextID()
                    ))));
                }
            }
        }
        Ok(())
    }

    fn getDerivedReferenceContextFromSlices(slices: &[Slice]) -> io::Result<ReferenceContext> {
        let first = slices.first().ok_or_else(|| {
            cram(CRAMException::withMessage(
                "Cannot construct a container without any slices",
            ))
        })?;
        let reference = first.getAlignmentContext().getReferenceContext();
        // A second distinct reference is sufficient. No set allocation is needed.
        if slices[1..]
            .iter()
            .any(|slice| slice.getAlignmentContext().getReferenceContext() != reference)
        {
            return Ok(ReferenceContext::MULTIPLE_REFERENCE_CONTEXT);
        }
        Ok(reference)
    }

    fn getDerivedAlignmentContext(
        slices: &[Slice],
        reference: ReferenceContext,
    ) -> io::Result<AlignmentContext> {
        if reference.isMultiRef() {
            return Ok(AlignmentContext::MULTIPLE_REFERENCE_CONTEXT);
        }
        if reference.isUnmappedUnplaced() {
            return Ok(AlignmentContext::UNMAPPED_UNPLACED_CONTEXT);
        }
        let mut start = i32::MAX;
        let mut past_end = i32::MIN;
        for slice in slices {
            let context = slice.getAlignmentContext();
            start = start.min(context.getAlignmentStart());
            past_end = past_end.max(
                context
                    .getAlignmentStart()
                    .wrapping_add(context.getAlignmentSpan()),
            );
        }
        let span = past_end.wrapping_sub(start);
        AlignmentContext::validateAlignmentContext(true, reference, start, span).map_err(cram)?;
        Ok(AlignmentContext::new(reference, start, span))
    }

    pub fn toString(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Container {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} offset {} nSlices {}",
            self.header,
            self.offset,
            self.slices.len()
        )
    }
}
