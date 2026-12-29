/*
 * ****************************************************************************
 * Copyright 2013 EMBL-EBI
 * <p/>
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at4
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

//! A CRAM slice, including its serialized header, delayed record decoding,
//! per-reference indexing and mate metadata. Slices in one container share a
//! compression header. Release any mutable header guard before using a slice.
#![allow(non_snake_case)]

use super::{
    block::{Block, BlockContentType},
    AlignmentContext, AlignmentSpan, CRAMCodecModelContext, CRAMCompressionRecord as Record,
    CompressionHeader, CompressorCache, SliceBlocks, SliceBlocksReadStreams,
};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{
    cram::{
        build::CRAMReferenceRegion,
        common::{CRAMVersion, CramVersions},
        encoding::{reader::CramRecordReader, writer::CramRecordWriter},
        io::{CramInput, CramIntArray, InputStreamUtils, ITF8, LTF8},
        r#ref::ReferenceContext,
        BAIEntry, CRAIEntry, CRAMException,
    },
    cram_ahead::SliceDigest,
    util::{heap_limit, BinaryCodec, Log, SequenceUtil},
    BinaryTagCodec, SAMBinaryTagAndValue, SAMRecord, ValidationStringency,
};
use java_behavior::hash_map::JavaHashMap;
use std::{
    cell::{Ref, RefCell, RefMut},
    collections::HashMap,
    fmt,
    io::{self, ErrorKind, Write},
    rc::Rc,
};

type Header = Rc<RefCell<CompressionHeader>>;

enum Embedded {
    External(i32),
    Separate(Block),
}

pub struct Slice {
    version: CRAMVersion,
    alignment: AlignmentContext,
    records: i32,
    counter: i64,
    block_count: i32,
    content_ids: Option<Vec<i32>>,
    embedded_id: i32,
    md5: [u8; 16],
    tags: Option<SAMBinaryTagAndValue>,
    header: Header,
    blocks: SliceBlocks,
    container_offset: i64,
    slice_header: Option<Block>,
    embedded: Option<Embedded>,
    base_count: i64,
    mapped: i32,
    unmapped: i32,
    unplaced: i32,
    slice_offset: i32,
    block_bytes: i32,
    landmark: i32,
}

/// What a slice knows about its records.
pub(crate) struct SliceOutline {
    pub(crate) alignment: AlignmentContext,
    pub(crate) md5: [u8; 16],
    records: i32,
    base_count: i32,
    mapped: i32,
    unmapped: i32,
    unplaced: i32,
}
impl SliceOutline {
    pub(crate) fn of(records: &[Record]) -> io::Result<Self> {
        let mut reference = None;
        let mut start = i32::MAX;
        let mut end = SAMRecord::NO_ALIGNMENT_START;
        let mut base_count = 0i32;
        let (mut mapped, mut unmapped, mut unplaced) = (0, 0, 0);
        for record in records {
            base_count = base_count.wrapping_add(record.getReadLength());
            let current = if record.isPlaced() {
                let r = ReferenceContext::new(record.getReferenceIndex()).map_err(cram)?;
                start = start.min(record.getAlignmentStart());
                end = end.max(record.getAlignmentEnd());
                if record.isSegmentUnmapped() {
                    unmapped += 1;
                } else {
                    mapped += 1;
                }
                r
            } else {
                ReferenceContext::UNMAPPED_UNPLACED_CONTEXT
            };
            if record.getAlignmentStart() == SAMRecord::NO_ALIGNMENT_START {
                unplaced += 1;
            }
            reference = Some(match reference {
                Some(r) if r != current => ReferenceContext::MULTIPLE_REFERENCE_CONTEXT,
                _ => current,
            });
        }
        let reference = reference.unwrap_or(ReferenceContext::UNMAPPED_UNPLACED_CONTEXT);
        let alignment = if reference.isMappedSingleRef() {
            let span = end.wrapping_sub(start).wrapping_add(1);
            AlignmentContext::validateAlignmentContext(true, reference, start, span)
                .map_err(cram)?;
            AlignmentContext::new(reference, start, span)
        } else if reference.isUnmappedUnplaced() {
            AlignmentContext::UNMAPPED_UNPLACED_CONTEXT
        } else {
            AlignmentContext::MULTIPLE_REFERENCE_CONTEXT
        };
        Ok(Self {
            alignment,
            md5: [0; 16],
            records: records.len() as i32,
            base_count,
            mapped,
            unmapped,
            unplaced,
        })
    }
}

impl Slice {
    pub const UNINITIALIZED_INDEXING_PARAMETER: i32 = -1;
    pub const EMBEDDED_REFERENCE_ABSENT_CONTENT_ID: i32 = -1;

    /// Read blocks without decoding the records. Base and mapping counts
    /// are not present in the serialized header and remain zero on this path.
    pub fn fromInputStream(
        version: &CRAMVersion,
        header: Header,
        input: &mut (impl CramInput + ?Sized),
        container_offset: i64,
    ) -> io::Result<Self> {
        let block = Block::read(version, input)?;
        if block.getContentType() != BlockContentType::MAPPED_SLICE {
            return Err(thrown::runtime(
                ErrorKind::InvalidData,
                format!(
                    "Slice Header Block expected, found:  {}",
                    block.getContentType()
                ),
            ));
        }
        let mut data = block.getRawContent()?;
        let reference = ReferenceContext::new(ITF8::readUnsignedITF8(&mut data)?).map_err(cram)?;
        let start = ITF8::readUnsignedITF8(&mut data)?;
        let span = ITF8::readUnsignedITF8(&mut data)?;
        let records = ITF8::readUnsignedITF8(&mut data)?;
        let counter = LTF8::readUnsignedLTF8(&mut data)?;
        let block_count = ITF8::readUnsignedITF8(&mut data)?;
        let content_ids = Some(CramIntArray::arrayAsList(&mut data)?);
        let embedded_id = ITF8::readUnsignedITF8(&mut data)?;
        let mut md5 = [0u8; 16];
        InputStreamUtils::readFullyRange(&mut data, &mut md5, 0, 16)?;
        let tags = if version.getMajor() >= CramVersions::CRAM_v3.getMajor() {
            BinaryTagCodec::readTags(
                data,
                0,
                data.len() as i32,
                ValidationStringency::DEFAULT_STRINGENCY,
            )
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?
        } else {
            None
        };
        let blocks = SliceBlocks::fromInputStream(version, block_count, input)?;
        let embedded = if embedded_id == Self::EMBEDDED_REFERENCE_ABSENT_CONTENT_ID {
            None
        } else {
            let external = blocks.getExternalBlock(embedded_id);
            check_embedded(external)?;
            Some(Embedded::External(embedded_id))
        };
        Ok(Self {
            version: *version,
            alignment: AlignmentContext::new(reference, start, span),
            records,
            counter,
            block_count,
            content_ids,
            embedded_id,
            md5,
            tags,
            header,
            blocks,
            container_offset,
            slice_header: Some(block),
            embedded,
            base_count: 0,
            mapped: 0,
            unmapped: 0,
            unplaced: 0,
            slice_offset: Self::UNINITIALIZED_INDEXING_PARAMETER,
            block_bytes: Self::UNINITIALIZED_INDEXING_PARAMETER,
            landmark: Self::UNINITIALIZED_INDEXING_PARAMETER,
        })
    }

    /// Build and encode a slice, updating mate flags and distances on the
    /// input records. The compression header's dictionary must already be
    /// assigned to these records by the container's header factory.
    pub fn new(
        records: &mut [Record],
        header: Header,
        container_offset: i64,
        global_counter: i64,
    ) -> io::Result<Self> {
        if global_counter < 0 {
            return Err(argument("record counter must be >= 0"));
        }
        let outline = SliceOutline::of(records)?;
        let context = Self::prepare(records);
        let blocks = {
            let h = header
                .try_borrow()
                .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
            let mut writer = CramRecordWriter::new(&h, outline.alignment.getReferenceContext())?;
            let start = outline.alignment.getAlignmentStart();
            writer.writeToSliceBlocks(Some(&context), records, start)?
        };
        Ok(Self::fromOutline(
            outline,
            header,
            blocks,
            container_offset,
            global_counter,
        ))
    }

    /// The model of the qualities, and the links between mates in the records.
    pub(crate) fn prepare(records: &mut [Record]) -> CRAMCodecModelContext {
        let mut context = CRAMCodecModelContext::new();
        context.populateFromRecords(records);
        link_mates(records);
        context
    }

    pub(crate) fn fromOutline(
        outline: SliceOutline,
        header: Header,
        blocks: SliceBlocks,
        container_offset: i64,
        global_counter: i64,
    ) -> Self {
        Self {
            version: CramVersions::DEFAULT_CRAM_VERSION,
            alignment: outline.alignment,
            records: outline.records,
            counter: global_counter,
            block_count: 1 + blocks.getNumberOfExternalBlocks(),
            content_ids: None,
            embedded_id: Self::EMBEDDED_REFERENCE_ABSENT_CONTENT_ID,
            md5: outline.md5,
            tags: None,
            header,
            blocks,
            container_offset,
            slice_header: None,
            embedded: None,
            base_count: i64::from(outline.base_count),
            mapped: outline.mapped,
            unmapped: outline.unmapped,
            unplaced: outline.unplaced,
            slice_offset: Self::UNINITIALIZED_INDEXING_PARAMETER,
            block_bytes: Self::UNINITIALIZED_INDEXING_PARAMETER,
            landmark: Self::UNINITIALIZED_INDEXING_PARAMETER,
        }
    }

    pub fn getCramVersion(&self) -> CRAMVersion {
        self.version
    }
    pub fn getSliceHeaderBlock(&self) -> Option<&Block> {
        self.slice_header.as_ref()
    }
    pub fn getSliceHeaderBlockMut(&mut self) -> Option<&mut Block> {
        self.slice_header.as_mut()
    }
    pub fn getAlignmentContext(&self) -> AlignmentContext {
        self.alignment
    }
    pub fn getSliceBlocks(&self) -> &SliceBlocks {
        &self.blocks
    }
    pub fn getNumberOfRecords(&self) -> i32 {
        self.records
    }
    pub fn getGlobalRecordCounter(&self) -> i64 {
        self.counter
    }
    pub fn getNumberOfBlocks(&self) -> i32 {
        self.block_count
    }
    pub fn getContentIDs(&self) -> Option<&[i32]> {
        self.content_ids.as_deref()
    }
    pub fn getContentIDsMut(&mut self) -> Option<&mut Vec<i32>> {
        self.content_ids.as_mut()
    }
    pub fn getReferenceMD5(&self) -> &[u8; 16] {
        &self.md5
    }
    pub fn getReferenceMD5Mut(&mut self) -> &mut [u8; 16] {
        &mut self.md5
    }
    pub fn getByteOffsetOfSliceHeaderBlock(&self) -> i32 {
        self.slice_offset
    }
    pub fn setByteOffsetOfSliceHeaderBlock(&mut self, offset: i32) {
        self.slice_offset = offset;
    }
    pub fn getByteSizeOfSliceBlocks(&self) -> i32 {
        self.block_bytes
    }
    pub fn setByteSizeOfSliceBlocks(&mut self, size: i32) {
        self.block_bytes = size;
    }
    pub fn setLandmarkIndex(&mut self, landmark: i32) {
        self.landmark = landmark;
    }
    pub fn getBaseCount(&self) -> i64 {
        self.base_count
    }
    pub fn getSliceTags(&self) -> Option<&SAMBinaryTagAndValue> {
        self.tags.as_ref()
    }
    pub fn getSliceTagsMut(&mut self) -> Option<&mut SAMBinaryTagAndValue> {
        self.tags.as_mut()
    }
    pub fn getCompressionHeader(&self) -> Ref<'_, CompressionHeader> {
        self.header.borrow()
    }
    pub fn getCompressionHeaderMut(&self) -> RefMut<'_, CompressionHeader> {
        self.header.borrow_mut()
    }
    pub fn sharedCompressionHeader(&self) -> Header {
        Rc::clone(&self.header)
    }

    pub fn setEmbeddedReferenceContentID(&mut self, id: i32) -> io::Result<()> {
        if self.embedded_id != Self::EMBEDDED_REFERENCE_ABSENT_CONTENT_ID && self.embedded_id != id
        {
            return Err(failure(format!(
                "Can't reset embedded reference content ID (old {} new {id})",
                self.embedded_id
            )));
        }
        if let Some(block) = self.getEmbeddedReferenceBlock() {
            if block.getContentId() != id {
                return Err(failure(format!("Attempt to set embedded reference block content ID ({id}) that is in conflictwith the content ID ({}) of the existing reference block ID",block.getContentId())));
            }
        }
        self.embedded_id = id;
        Ok(())
    }
    pub fn getEmbeddedReferenceContentID(&self) -> i32 {
        self.embedded_id
    }

    pub fn setEmbeddedReferenceBlock(&mut self, block: impl Into<Option<Block>>) -> io::Result<()> {
        let block = block.into();
        let id = check_embedded(block.as_ref())?.getContentId();
        if self.embedded.is_some() {
            return Err(failure("Can't reset the slice embedded reference block"));
        }
        if self.embedded_id != Self::EMBEDDED_REFERENCE_ABSENT_CONTENT_ID && self.embedded_id != id
        {
            return Err(failure(format!(
                "Embedded reference block content id ({id}) conflicts with existing block if ({})",
                self.embedded_id
            )));
        }
        self.setEmbeddedReferenceContentID(id)?;
        // This Java setter does not append a new block to the encoded slice.
        self.embedded = block.map(Embedded::Separate);
        Ok(())
    }
    pub fn getEmbeddedReferenceBlock(&self) -> Option<&Block> {
        match self.embedded.as_ref()? {
            Embedded::External(id) => self.blocks.getExternalBlock(*id),
            Embedded::Separate(block) => Some(block),
        }
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// Decompress only once. An unsuccessful attempt to pack has consumed
    /// cursors, but has neither consulted the reference nor logged a warning.
    pub(crate) fn read_payload(
        &self,
        cache: &mut CompressorCache,
    ) -> io::Result<crate::htsjdk::samtools::cram_ahead::Payload> {
        use crate::htsjdk::samtools::cram_ahead::{Payload, Plan};
        let header = self
            .header
            .try_borrow()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
        let mut streams = SliceBlocksReadStreams::new(&self.blocks, cache)?;
        if let Some(plan) = Plan::new(
            &header,
            self.alignment.getReferenceContext(),
            self.alignment.getAlignmentStart(),
            self.records,
            self.counter,
        ) {
            if let Some(batch) = plan.read(&mut streams) {
                return Ok(Payload::Records(batch));
            }
            streams.rewind()?;
        }
        Ok(Payload::Blocks(streams))
    }

    pub fn deserializeCRAMRecords(
        &self,
        cache: &mut CompressorCache,
        stringency: ValidationStringency,
    ) -> io::Result<Vec<Record>> {
        let header = self
            .header
            .try_borrow()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
        let mut streams = SliceBlocksReadStreams::new(&self.blocks, cache)?;
        self.read_records(&header, &mut streams, stringency)
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn read_records(
        &self,
        header: &CompressionHeader,
        streams: &mut SliceBlocksReadStreams,
        stringency: ValidationStringency,
    ) -> io::Result<Vec<Record>> {
        let mut reader = CramRecordReader::new(
            header,
            self.alignment.getReferenceContext(),
            streams,
            stringency,
        )?;
        if self.records < 0 {
            return Err(argument(format!("Illegal Capacity: {}", self.records)));
        }
        // Reserve a complete default slice, never an unbounded file count.
        let mut records = Vec::with_capacity(self.records.min(10_000) as usize);
        let mut start = self.alignment.getAlignmentStart();
        // A few bytes can state many records or long reads. Java holds all of them at once: an
        // object of more than 100 bytes for each record, and then its bases.
        let mut bases = 0;
        for i in 0..self.records {
            if i % (1 << 16) == 0 {
                heap_limit::fits(100 * i as u64)?;
            }
            let record = reader.readCRAMRecord(self.counter.wrapping_add(i64::from(i)), start)?;
            start = record.getAlignmentStart();
            if !record.isUnknownBases() {
                bases += record.getReadLength().max(0) as u64;
            }
            records.push(record);
        }
        heap_limit::fits(bases)?;
        Ok(records)
    }
    /// Recover mate links and names before restoring individual records.
    /// Changes made before a normalization failure remain visible.
    pub fn normalizeCRAMRecords(
        &self,
        records: &mut [Record],
        region: &mut CRAMReferenceRegion<'_>,
    ) -> io::Result<()> {
        self.normalizeCRAMRecordsWithWarning(records, region, |class, message| {
            Log::getInstance(class).warn([message]);
        })
    }
    fn log(message: &str) {
        Log::getInstance("Slice").warn([message]);
    }
    /// The callback gets the class that warns, `CRAMReferenceRegion` or `Slice`, and the message.
    pub fn normalizeCRAMRecordsWithWarning(
        &self,
        records: &mut [Record],
        region: &mut CRAMReferenceRegion<'_>,
        mut warn: impl FnMut(&str, &str),
    ) -> io::Result<()> {
        let header = self
            .header
            .try_borrow()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
        let reference = self.alignment.getReferenceContext();
        self.prepare_reference(&header, region, &mut warn)?;

        Self::restore_mates(records, self.counter)?;
        for record in records.iter_mut().filter(|r| !r.isSegmentUnmapped()) {
            if header.isReferenceRequired() && reference.isMultiRef() && !record.isUnknownBases() {
                Self::fetch_record(
                    region,
                    record.getReferenceIndex(),
                    record.getAlignmentStart(),
                    record.getAlignmentEnd(),
                    &mut warn,
                )?;
            }
            let matrix=header.getSubstitutionMatrix().ok_or_else(||thrown::null_pointer(ErrorKind::InvalidData, "Cannot invoke \"htsjdk.samtools.cram.structure.SubstitutionMatrix.base(byte, byte)\" because \"substitutionMatrix\" is null"))?;
            record
                .restoreBasesAndTags(region, matrix)
                .map_err(invalid)?;
        }
        for record in records {
            record.resolveQualityScores().map_err(invalid)?;
            record.setIsNormalized();
        }
        Ok(())
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn prepare_reference(
        &self,
        header: &CompressionHeader,
        region: &mut CRAMReferenceRegion<'_>,
        mut warn: impl FnMut(&str, &str),
    ) -> io::Result<()> {
        let reference = self.alignment.getReferenceContext();
        let start = self.alignment.getAlignmentStart().wrapping_sub(1);
        if header.isReferenceRequired() {
            if reference.isMappedSingleRef() {
                self.fetch_single(region, &mut warn)?;
            }
        } else if let Some(block) = self.getEmbeddedReferenceBlock() {
            let data = CompressorCache::embedded(block)?;
            region
                .setEmbeddedReferenceBases(
                    data,
                    reference.getReferenceSequenceID().map_err(cram)?,
                    start,
                )
                .map_err(invalid)?;
        }

        Ok(())
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn fetch_record(
        region: &mut CRAMReferenceRegion<'_>,
        index: i32,
        start: i32,
        end: i32,
        mut warn: impl FnMut(&str, &str),
    ) -> io::Result<()> {
        let start = start.wrapping_sub(1);
        region.fetchRegion(index, start, end.wrapping_sub(start), |message| {
            warn("CRAMReferenceRegion", message)
        })
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn fetch_single(
        &self,
        region: &mut CRAMReferenceRegion<'_>,
        mut warn: impl FnMut(&str, &str),
    ) -> io::Result<()> {
        let reference = self.alignment.getReferenceContext();
        let start = self.alignment.getAlignmentStart().wrapping_sub(1);
        region.fetchRegion(
            reference.getReferenceContextID(),
            start,
            self.alignment.getAlignmentSpan(),
            |message| warn("CRAMReferenceRegion", message),
        )?;
        let mut ahead = region.ahead.take();
        let prediction = ahead.as_deref_mut().and_then(|reader| reader.take_digest());
        self.validate_digest(region, |message| warn("Slice", message), prediction)?;
        if let Some(reader) = ahead {
            reader.predict_digests(region);
        }
        Ok(())
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn restore_mates(records: &mut [Record], counter: i64) -> io::Result<()> {
        for i in 0..records.len() {
            let record = &records[i];
            if record.isReadPaired() && !record.isDetached() && record.isHasMateDownStream() {
                let next = record
                    .getSequentialIndex()
                    .wrapping_add(i64::from(record.getRecordsToNextFragment()))
                    .wrapping_add(1)
                    .wrapping_sub(counter) as i32;
                if next as usize >= records.len() {
                    return Err(thrown::list_index(
                        ErrorKind::InvalidData,
                        format!("Index {next} out of bounds for length {}", records.len()),
                    ));
                }
                records[i].setNextSegment(Some(next as usize));
                records[next as usize].setPreviousSegment(Some(i));
            }
        }
        for i in 0..records.len() {
            if records[i].getPreviousSegment().is_none() && records[i].getNextSegment().is_some() {
                Record::restoreMateInfo(records, i).map_err(invalid)?;
            }
        }
        for i in 0..records.len() {
            Record::assignReadNameInSlice(records, i).map_err(invalid)?;
        }
        Ok(())
    }

    /// Write a new slice header and then the stored blocks. The version
    /// argument controls checksums and whether SAM binary tags are emitted.
    pub fn write(
        &mut self,
        version: &CRAMVersion,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<()> {
        let mut data = Vec::new();
        ITF8::writeUnsignedITF8(
            self.alignment.getReferenceContext().getReferenceContextID(),
            &mut data,
        )?;
        ITF8::writeUnsignedITF8(self.alignment.getAlignmentStart(), &mut data)?;
        ITF8::writeUnsignedITF8(self.alignment.getAlignmentSpan(), &mut data)?;
        ITF8::writeUnsignedITF8(self.records, &mut data)?;
        LTF8::writeUnsignedLTF8(self.counter, &mut data)?;
        ITF8::writeUnsignedITF8(self.block_count, &mut data)?;
        let ids = self.content_ids.insert(self.blocks.getExternalContentIDs());
        CramIntArray::write(ids, &mut data)?;
        ITF8::writeUnsignedITF8(self.embedded_id, &mut data)?;
        data.extend_from_slice(&self.md5);
        if version.getMajor() >= CramVersions::CRAM_v3.getMajor() {
            if let Some(head) = &self.tags {
                let mut binary = BinaryCodec::fromOutputStream(&mut data);
                let mut codec = BinaryTagCodec::new(&mut binary);
                for tag in head.iter() {
                    codec
                        .writeTag(tag.tag(), tag.value(), tag.isUnsignedArray())
                        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
                }
                binary.close()?;
            }
        }
        self.slice_header
            .insert(Block::createRawSliceHeaderBlock(data)?)
            .write(version, output)?;
        self.blocks.writeBlocks(version, output)
    }

    fn validate_span(
        &self,
        region: &CRAMReferenceRegion<'_>,
        warn: impl FnOnce(&str),
    ) -> io::Result<()> {
        let context = self.alignment.getReferenceContext();
        if context.isUnmappedUnplaced() {
            return Ok(());
        }
        let start = self.alignment.getAlignmentStart();
        let span = self.alignment.getAlignmentSpan();
        if region.getCurrentReferenceBases().is_none() && start > 0 && context.isMappedSingleRef() {
            return Err(failure("No reference bases found for mapped slice ."));
        }
        if start.wrapping_sub(1) < region.getRegionStart() || span > region.getRegionLength() {
            warn(&format!("Slice mapped outside of reference bases length {}: slice reference context={context}, start={start}, span={span}, counter={}.",region.getFullContigLength(),self.counter));
        }
        Ok(())
    }

    // Equivalence: EQH-CRAM-AHEAD
    fn reference_digest(
        &self,
        region: &CRAMReferenceRegion<'_>,
        prediction: Option<SliceDigest>,
    ) -> io::Result<[u8; 16]> {
        let bases = region.getCurrentReferenceBases().ok_or_else(|| {
            thrown::null_pointer(
                ErrorKind::InvalidData,
                "Cannot read the array length because \"referenceBases\" is null",
            )
        })?;
        let span = self.alignment.getAlignmentSpan().min(bases.len() as i32);
        if let Some(prediction) = prediction {
            if let Some(digest) = bases
                .get(..span as usize)
                .and_then(|actual| prediction.finish(actual))
            {
                return Ok(digest);
            }
        }
        SequenceUtil::calculateMD5(bases, 0, span).map_err(invalid)
    }

    pub fn validateReferenceBases(&self, region: &CRAMReferenceRegion<'_>) -> io::Result<()> {
        self.validateReferenceBasesWithWarning(region, Self::log)
    }
    pub fn validateReferenceBasesWithWarning(
        &self,
        region: &CRAMReferenceRegion<'_>,
        warn: impl FnOnce(&str),
    ) -> io::Result<()> {
        self.validate_digest(region, warn, None)
    }

    // Equivalence: EQH-CRAM-AHEAD
    fn validate_digest(
        &self,
        region: &CRAMReferenceRegion<'_>,
        warn: impl FnOnce(&str),
        prediction: Option<SliceDigest>,
    ) -> io::Result<()> {
        if self.alignment.getReferenceContext().isMappedSingleRef()
            && self.getCompressionHeader().isReferenceRequired()
        {
            self.validate_span(region, warn)?;
            if self.reference_digest(region, prediction)? != self.md5 {
                // Both the upstream format and its final argument end with a period.
                return Err(failure(format!(
                    "The MD5 for the reference failed to validate against the expected value {}. This indicates that the supplied reference is not the one originally used to create the CRAM..",
                    SequenceUtil::md5DigestToString(&self.md5)
                )));
            }
        }
        Ok(())
    }

    pub fn setReferenceMD5(&mut self, region: &CRAMReferenceRegion<'_>) -> io::Result<()> {
        self.setReferenceMD5WithWarning(region, Self::log)
    }
    pub fn setReferenceMD5WithWarning(
        &mut self,
        region: &CRAMReferenceRegion<'_>,
        warn: impl FnOnce(&str),
    ) -> io::Result<()> {
        self.validate_span(region, warn)?;
        self.md5 = if !self.alignment.getReferenceContext().isMappedSingleRef()
            && self.alignment.getAlignmentStart() < 1
        {
            [0; 16]
        } else {
            self.reference_digest(region, None)?
        };
        Ok(())
    }

    fn check_index(&self, bai: bool) -> io::Result<()> {
        let index = if bai { "BAI" } else { "CRAI" };
        let mut errors = String::new();
        let mut check = |value, label| {
            if value == Self::UNINITIALIZED_INDEXING_PARAMETER {
                errors.push_str(&format!(
                    "Cannot index this Slice for {index} because its {label} is unknown.\n"
                ));
            }
        };
        check(self.slice_offset, "byteOffsetFromCompressionHeaderStart");
        if bai {
            check(self.landmark, "index");
        } else {
            check(self.block_bytes, "byteSize");
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(failure(errors))
        }
    }

    pub fn getMultiRefAlignmentSpans(
        &self,
        cache: &mut CompressorCache,
        stringency: ValidationStringency,
    ) -> io::Result<MultiRefAlignmentSpans> {
        if !self.alignment.getReferenceContext().isMultiRef() {
            return Err(thrown::state(
                ErrorKind::InvalidData,
                "can only create multiref span reader for multiref context slice",
            ));
        }
        let mut spans = JavaHashMap::new();
        for record in self.deserializeCRAMRecords(cache, stringency)? {
            let start = record.getAlignmentStart();
            let (reference, span) = if record.isSegmentUnmapped()
                && start == SAMRecord::NO_ALIGNMENT_START
            {
                (
                    ReferenceContext::UNMAPPED_UNPLACED_CONTEXT,
                    AlignmentSpan::new(0, 0, 0, 1, 1),
                )
            } else {
                let reference = ReferenceContext::new(record.getReferenceIndex()).map_err(cram)?;
                let span = if record.isSegmentUnmapped() {
                    AlignmentSpan::new(start, record.getReadLength(), 0, 1, 0)
                } else {
                    // Multi-reference index spans use end - start here.
                    AlignmentSpan::new(start, record.getAlignmentEnd().wrapping_sub(start), 1, 0, 0)
                };
                (reference, span)
            };
            spans.merge(reference, span, |old, new| {
                Some(AlignmentSpan::combine(&old, &new))
            });
        }
        Ok(MultiRefAlignmentSpans(spans))
    }

    pub fn getCRAIEntries(&self, cache: &mut CompressorCache) -> io::Result<Vec<CRAIEntry>> {
        self.check_index(false)?;
        let entry = |reference: ReferenceContext, start, span| {
            CRAIEntry::new(
                reference.getReferenceContextID(),
                start,
                span,
                self.container_offset,
                self.slice_offset,
                self.block_bytes,
            )
            .map_err(cram)
        };
        let reference = self.alignment.getReferenceContext();
        if !reference.isMultiRef() {
            return Ok(vec![entry(
                reference,
                self.alignment.getAlignmentStart(),
                self.alignment.getAlignmentSpan(),
            )?]);
        }
        let spans =
            self.getMultiRefAlignmentSpans(cache, ValidationStringency::DEFAULT_STRINGENCY)?;
        let mut result = Vec::with_capacity(spans.len());
        for (key, span) in spans.iter() {
            result.push(entry(
                *key,
                span.getAlignmentStart(),
                span.getAlignmentSpan(),
            )?);
        }
        result.sort_by(|a, b| a.compareTo(b).cmp(&0));
        Ok(result)
    }

    /// Preserve the span map's order for mapped entries, then append the
    /// unplaced entry when present.
    pub fn getBAIEntries(&self, cache: &mut CompressorCache) -> io::Result<Vec<BAIEntry>> {
        self.check_index(true)?;
        let entry = |key, span| {
            BAIEntry::new(
                key,
                span,
                self.container_offset,
                i64::from(self.slice_offset),
                self.landmark,
            )
            .map_err(cram)
        };
        let reference = self.alignment.getReferenceContext();
        if !reference.isMultiRef() {
            let alignment = if reference.isUnmappedUnplaced() {
                AlignmentContext::UNMAPPED_UNPLACED_CONTEXT
            } else {
                self.alignment
            };
            let span = AlignmentSpan::fromAlignmentContext(
                &alignment,
                self.mapped,
                self.unmapped,
                self.unplaced,
            );
            return Ok(vec![entry(reference, span)?]);
        }
        let spans = self.getMultiRefAlignmentSpans(cache, ValidationStringency::LENIENT)?;
        let mut result = Vec::with_capacity(spans.len());
        for (key, span) in spans.iter() {
            if !key.isUnmappedUnplaced() {
                result.push(entry(*key, *span)?);
            }
        }
        let unplaced = ReferenceContext::UNMAPPED_UNPLACED_CONTEXT;
        if let Some(span) = spans.get(&unplaced) {
            result.push(entry(unplaced, *span)?);
        }
        Ok(result)
    }
    pub fn toString(&self) -> String {
        self.to_string()
    }
}
impl fmt::Display for Slice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // HTSJDK prints the unmapped count in both of the final count slots.
        write!(f,"slice: {} globalRecordCounter={}, nRecords={}, sliceHeaderOffset={}, sizeOfBlocks={}, landmark={}, mapped/unmapped/unplaced: {}/{}/{}, md5={}",
            self.alignment,self.counter,self.records,self.slice_offset,self.block_bytes,self.landmark,
            self.mapped,self.unmapped,self.unmapped,SequenceUtil::md5DigestToString(&self.md5))
    }
}

/// Read-only index spans in the iteration order of Java's map, for a stable
/// native hash code of the reference type. Java enum hashes vary between
/// processes, so compare spans across runtimes by reference ID.
#[derive(Debug, Default)]
pub struct MultiRefAlignmentSpans(JavaHashMap<ReferenceContext, AlignmentSpan>);
impl MultiRefAlignmentSpans {
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn get(&self, key: &ReferenceContext) -> Option<&AlignmentSpan> {
        self.0.get(key)
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&ReferenceContext, &AlignmentSpan)> {
        self.0.iter()
    }
}

fn link_mates(records: &mut [Record]) {
    let mut pending: HashMap<Option<String>, usize> = HashMap::new();
    for i in 0..records.len() {
        let record = &records[i];
        if !record.isReadPaired() || record.isSecondaryAlignment() || record.isSupplementary() {
            continue;
        }
        let name = record.getReadName().map(str::to_owned);
        if let Some(previous) = pending.remove(&name) {
            let earlier = &records[previous];
            let size = Record::computeInsertSize(earlier, record);
            if earlier.getTemplateSize() != size || record.getTemplateSize() != size.wrapping_neg()
            {
                continue;
            }
            records[previous].setDetached(false);
            records[previous].setHasMateDownStream(true);
            records[previous].setRecordsToNextFragment((i - previous - 1) as i32);
            records[i].setDetached(false);
            records[i].setHasMateDownStream(false);
        } else {
            pending.insert(name, i);
        }
    }
}

fn check_embedded(block: Option<&Block>) -> io::Result<&Block> {
    let block = block
        .ok_or_else(|| argument("Embedded reference block must be non-null cannot be null."))?;
    let id = block.getContentId();
    if id == Slice::EMBEDDED_REFERENCE_ABSENT_CONTENT_ID {
        return Err(argument(format!(
            "Invalid content ID ({id}) for embedded reference block"
        )));
    }
    if block.getContentType() != BlockContentType::EXTERNAL {
        return Err(argument(format!(
            "Invalid embedded reference block type ({})",
            block.getContentType()
        )));
    }
    Ok(block)
}
fn cram(e: CRAMException) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, e)
}
fn failure(reason: impl Into<String>) -> io::Error {
    cram(CRAMException::withMessage(reason))
}
fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
fn argument(reason: impl Into<String>) -> io::Error {
    thrown::argument(ErrorKind::InvalidInput, reason)
}
