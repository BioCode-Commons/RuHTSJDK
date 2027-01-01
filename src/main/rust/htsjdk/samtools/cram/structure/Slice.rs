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
use crate::htsjdk::samtools::{
    cram::{
        build::CRAMReferenceRegion,
        common::{CRAMVersion, CramVersions},
        encoding::{reader::CramRecordReader, writer::CramRecordWriter},
        io::{CramInput, CramIntArray, InputStreamUtils, ITF8, LTF8},
        r#ref::ReferenceContext,
        BAIEntry, CRAIEntry, CRAMException,
    },
    util::{BinaryCodec, SequenceUtil},
    BinaryTagCodec, SAMBinaryTagAndValue, SAMRecord, ValidationStringency,
};
use std::{
    cell::{Ref, RefCell, RefMut},
    collections::{BTreeMap, HashMap},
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
            return Err(invalid(format!(
                "Slice Header Block expected, found:  {}",
                block.getContentType()
            )));
        }
        let mut data = block.getRawContent()?;
        let reference = ReferenceContext::new(ITF8::readUnsignedITF8(&mut data)?).map_err(cram)?;
        let start = ITF8::readUnsignedITF8(&mut data)?;
        let span = ITF8::readUnsignedITF8(&mut data)?;
        let records = ITF8::readUnsignedITF8(&mut data)?;
        let counter = LTF8::readUnsignedLTF8(&mut data)?;
        let block_count = ITF8::readUnsignedITF8(&mut data)?;
        let content_ids = CramIntArray::arrayAsList(&mut data)?;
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
        let mut slice = Self {
            version: *version,
            alignment: AlignmentContext::new(reference, start, span),
            records,
            counter,
            block_count,
            content_ids: None,
            embedded_id,
            md5,
            tags: None,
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
        };
        slice.setContentIDs(content_ids);
        slice.setSliceTags(tags);
        Ok(slice)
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
        let mut reference = None;
        let mut start = i32::MAX;
        let mut end = SAMRecord::NO_ALIGNMENT_START;
        let mut base_count = 0i32;
        let (mut mapped, mut unmapped, mut unplaced) = (0, 0, 0);
        for record in records.iter() {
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
        let alignment = Self::getDerivedAlignmentContext(reference, start, end)?;
        let reference = alignment.getReferenceContext();
        let mut context = CRAMCodecModelContext::new();
        context.populateFromRecords(records);
        Self::linkMatesWithinSlice(records);
        let blocks = {
            let h = header
                .try_borrow()
                .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
            let mut writer = CramRecordWriter::new(&h, reference)?;
            writer.writeToSliceBlocks(Some(&context), records, alignment.getAlignmentStart())?
        };
        Ok(Self {
            version: CramVersions::DEFAULT_CRAM_VERSION,
            alignment,
            records: records.len() as i32,
            counter: global_counter,
            block_count: Self::caclulateNumberOfBlocks(&blocks),
            content_ids: None,
            embedded_id: Self::EMBEDDED_REFERENCE_ABSENT_CONTENT_ID,
            md5: [0; 16],
            tags: None,
            header,
            blocks,
            container_offset,
            slice_header: None,
            embedded: None,
            base_count: i64::from(base_count),
            mapped,
            unmapped,
            unplaced,
            slice_offset: Self::UNINITIALIZED_INDEXING_PARAMETER,
            block_bytes: Self::UNINITIALIZED_INDEXING_PARAMETER,
            landmark: Self::UNINITIALIZED_INDEXING_PARAMETER,
        })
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
    fn linkMatesWithinSlice(records: &mut [Record]) {
        use std::collections::hash_map::Entry;
        // Read names are stable during pairing. Each candidate is consumed
        // at most once, even on a template-length mismatch. Delay just the
        // flag updates until the borrowed names have been released.
        let mut pending: HashMap<Option<&str>, usize> = HashMap::new();
        let mut pairs = Vec::new();
        for (i, record) in records.iter().enumerate() {
            if !record.isReadPaired() || record.isSecondaryAlignment() || record.isSupplementary() {
                continue;
            }
            match pending.entry(record.getReadName()) {
                Entry::Vacant(entry) => {
                    entry.insert(i);
                }
                Entry::Occupied(entry) => {
                    let previous = entry.remove();
                    let earlier = &records[previous];
                    let size = Record::computeInsertSize(earlier, record);
                    if earlier.getTemplateSize() == size
                        && record.getTemplateSize() == size.wrapping_neg()
                    {
                        pairs.push((previous, i));
                    }
                }
            }
        }
        drop(pending);
        for (previous, i) in pairs {
            records[previous].setDetached(false);
            records[previous].setHasMateDownStream(true);
            records[previous].setRecordsToNextFragment((i - previous - 1) as i32);
            records[i].setDetached(false);
            records[i].setHasMateDownStream(false);
        }
    }

    fn getDerivedAlignmentContext(
        reference: Option<ReferenceContext>,
        start: i32,
        end: i32,
    ) -> io::Result<AlignmentContext> {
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
        Ok(alignment)
    }

    // Preserve the spelling of the original private Slice method.
    fn caclulateNumberOfBlocks(blocks: &SliceBlocks) -> i32 {
        1 + blocks.getNumberOfExternalBlocks()
    }

    fn setContentIDs(&mut self, ids: Vec<i32>) -> &[i32] {
        self.content_ids.insert(ids)
    }

    fn setSliceTags(&mut self, tags: Option<SAMBinaryTagAndValue>) {
        self.tags = tags;
    }

    fn getMappedReadsCount(&self) -> i32 {
        self.mapped
    }
    fn getUnmappedReadsCount(&self) -> i32 {
        self.unmapped
    }
    fn getUnplacedReadsCount(&self) -> i32 {
        self.unplaced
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

    pub fn deserializeCRAMRecords(
        &self,
        cache: &mut CompressorCache,
        stringency: ValidationStringency,
    ) -> io::Result<Vec<Record>> {
        self.fold_records(cache, stringency, Vec::with_capacity, Vec::push)
    }

    fn fold_records<T>(
        &self,
        cache: &mut CompressorCache,
        stringency: ValidationStringency,
        init: impl FnOnce(usize) -> T,
        mut accept: impl FnMut(&mut T, Record),
    ) -> io::Result<T> {
        let header = self
            .header
            .try_borrow()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
        let mut streams = SliceBlocksReadStreams::new(&self.blocks, cache)?;
        let mut reader = CramRecordReader::new(
            &header,
            self.alignment.getReferenceContext(),
            &mut streams,
            stringency,
        )?;
        if self.records < 0 {
            return Err(argument(format!("Illegal Capacity: {}", self.records)));
        }
        // Reserve a complete default slice, never an unbounded file count.
        let mut records = init(self.records.min(10_000) as usize);
        let mut start = self.alignment.getAlignmentStart();
        for i in 0..self.records {
            let record = reader.readCRAMRecord(self.counter.wrapping_add(i64::from(i)), start)?;
            start = record.getAlignmentStart();
            accept(&mut records, record);
        }
        Ok(records)
    }
    /// Recover mate links and names before restoring individual records.
    /// Changes made before a normalization failure remain visible.
    pub fn normalizeCRAMRecords(
        &self,
        records: &mut [Record],
        region: &mut CRAMReferenceRegion<'_>,
    ) -> io::Result<()> {
        self.normalizeCRAMRecordsWithWarning(records, region, |message| eprintln!("{message}"))
    }
    pub fn normalizeCRAMRecordsWithWarning(
        &self,
        records: &mut [Record],
        region: &mut CRAMReferenceRegion<'_>,
        mut warn: impl FnMut(&str),
    ) -> io::Result<()> {
        let header = self
            .header
            .try_borrow()
            .map_err(|e| io::Error::new(ErrorKind::WouldBlock, e))?;
        let reference = self.alignment.getReferenceContext();
        let start = self.alignment.getAlignmentStart().wrapping_sub(1);
        if header.isReferenceRequired() {
            if reference.isMappedSingleRef() {
                region.fetchRegion(
                    reference.getReferenceContextID(),
                    start,
                    self.alignment.getAlignmentSpan(),
                    &mut warn,
                )?;
                self.validateReferenceBasesWithWarning(region, &mut warn)?;
            }
        } else if let Some(block) = self.getEmbeddedReferenceBlock() {
            let data = block
                .getUncompressedContent(&mut CompressorCache::new())?
                .into_owned();
            region
                .setEmbeddedReferenceBases(
                    data,
                    reference.getReferenceSequenceID().map_err(cram)?,
                    start,
                )
                .map_err(invalid)?;
        }

        for i in 0..records.len() {
            let record = &records[i];
            if record.isReadPaired() && !record.isDetached() && record.isHasMateDownStream() {
                let next = record
                    .getSequentialIndex()
                    .wrapping_add(i64::from(record.getRecordsToNextFragment()))
                    .wrapping_add(1)
                    .wrapping_sub(self.counter) as i32;
                if next as usize >= records.len() {
                    return Err(invalid(format!(
                        "Index {next} out of bounds for length {}",
                        records.len()
                    )));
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
        for record in records.iter_mut().filter(|r| !r.isSegmentUnmapped()) {
            if header.isReferenceRequired() && reference.isMultiRef() && !record.isUnknownBases() {
                let start = record.getAlignmentStart().wrapping_sub(1);
                let span = record.getAlignmentEnd().wrapping_sub(start);
                region.fetchRegion(record.getReferenceIndex(), start, span, &mut warn)?;
            }
            let matrix=header.getSubstitutionMatrix().ok_or_else(||invalid(
                "Cannot invoke \"htsjdk.samtools.cram.structure.SubstitutionMatrix.base(byte, byte)\" because \"substitutionMatrix\" is null"
            ))?;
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

    /// Write a new slice header and then the stored blocks. The version
    /// argument controls checksums and whether SAM binary tags are emitted.
    pub fn write(
        &mut self,
        version: &CRAMVersion,
        output: &mut (impl Write + ?Sized),
    ) -> io::Result<()> {
        let data = self.createSliceHeaderBlockContent(version)?;
        self.slice_header
            .insert(Block::createRawSliceHeaderBlock(data)?)
            .write(version, output)?;
        self.blocks.writeBlocks(version, output)
    }

    fn createSliceHeaderBlockContent(&mut self, version: &CRAMVersion) -> io::Result<Vec<u8>> {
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
        let ids = self.setContentIDs(self.blocks.getExternalContentIDs());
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
        Ok(data)
    }

    fn validateAlignmentSpanForReference(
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

    fn referenceMD5IsValid(
        region: &CRAMReferenceRegion<'_>,
        alignment_span: i32,
        expected: &[u8],
    ) -> io::Result<bool> {
        Ok(Self::reference_digest(region, alignment_span)? == expected)
    }

    fn reference_digest(
        region: &CRAMReferenceRegion<'_>,
        alignment_span: i32,
    ) -> io::Result<[u8; 16]> {
        let bases = region.getCurrentReferenceBases().ok_or_else(|| {
            invalid("Cannot read the array length because \"referenceBases\" is null")
        })?;
        let span = alignment_span.min(bases.len() as i32);
        SequenceUtil::calculateMD5(bases, 0, span).map_err(invalid)
    }

    pub fn validateReferenceBases(&self, region: &CRAMReferenceRegion<'_>) -> io::Result<()> {
        self.validateReferenceBasesWithWarning(region, |msg| eprintln!("{msg}"))
    }
    pub fn validateReferenceBasesWithWarning(
        &self,
        region: &CRAMReferenceRegion<'_>,
        warn: impl FnOnce(&str),
    ) -> io::Result<()> {
        if self.alignment.getReferenceContext().isMappedSingleRef()
            && self.getCompressionHeader().isReferenceRequired()
        {
            self.validateAlignmentSpanForReference(region, warn)?;
            if !Self::referenceMD5IsValid(region, self.alignment.getAlignmentSpan(), &self.md5)? {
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
        self.setReferenceMD5WithWarning(region, |msg| eprintln!("{msg}"))
    }
    pub fn setReferenceMD5WithWarning(
        &mut self,
        region: &CRAMReferenceRegion<'_>,
        warn: impl FnOnce(&str),
    ) -> io::Result<()> {
        self.validateAlignmentSpanForReference(region, warn)?;
        self.md5 = if !self.alignment.getReferenceContext().isMappedSingleRef()
            && self.alignment.getAlignmentStart() < 1
        {
            [0; 16]
        } else {
            Self::reference_digest(region, self.alignment.getAlignmentSpan())?
        };
        Ok(())
    }

    fn baiIndexInitializationCheck(&self) -> io::Result<()> {
        self.check_index("BAI", self.landmark, "index")
    }
    fn craiIndexInitializationCheck(&self) -> io::Result<()> {
        self.check_index("CRAI", self.block_bytes, "byteSize")
    }
    fn check_index(&self, index: &str, value: i32, label: &str) -> io::Result<()> {
        let mut errors = String::new();
        let mut check = |value, label| {
            if value == Self::UNINITIALIZED_INDEXING_PARAMETER {
                errors.push_str(&format!(
                    "Cannot index this Slice for {index} because its {label} is unknown.\n"
                ));
            }
        };
        check(self.slice_offset, "byteOffsetFromCompressionHeaderStart");
        check(value, label);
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
            return Err(invalid(
                "can only create multiref span reader for multiref context slice",
            ));
        }
        let mut spans = BTreeMap::new();
        let mut order = SpanOrder::new();
        // An index only needs the spans. Drop each decoded record after
        // merging, but finish decoding the entire slice even on a bad span:
        // decoding errors precede span errors in the original two passes.
        self.fold_records(
            cache,
            stringency,
            |_| Ok(()),
            |result, record| {
                if result.is_ok() {
                    *result = Self::mergeRecordSpan(&record, &mut spans, &mut order);
                }
            },
        )??;
        Ok(MultiRefAlignmentSpans {
            keys: order.into_keys(),
            spans,
        })
    }

    fn mergeRecordSpan(
        record: &Record,
        spans: &mut BTreeMap<ReferenceContext, AlignmentSpan>,
        order: &mut SpanOrder,
    ) -> io::Result<()> {
        let start = record.getAlignmentStart();
        let (reference, span) =
            if record.isSegmentUnmapped() && start == SAMRecord::NO_ALIGNMENT_START {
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
        order.before_merge();
        spans
            .entry(reference)
            .and_modify(|old| *old = AlignmentSpan::combine(old, &span))
            .or_insert_with(|| {
                order.insert(reference);
                span
            });
        Ok(())
    }

    pub fn getCRAIEntries(&self, cache: &mut CompressorCache) -> io::Result<Vec<CRAIEntry>> {
        self.craiIndexInitializationCheck()?;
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
        self.baiIndexInitializationCheck()?;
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
                self.getMappedReadsCount(),
                self.getUnmappedReadsCount(),
                self.getUnplacedReadsCount(),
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

/// Read-only index spans in HashMap.merge encounter order using stable
/// native reference type hashes. Java enum hashes vary between processes,
/// so compare spans across runtimes by reference ID.
#[derive(Debug, Default)]
pub struct MultiRefAlignmentSpans {
    keys: Vec<ReferenceContext>,
    spans: BTreeMap<ReferenceContext, AlignmentSpan>,
}
impl MultiRefAlignmentSpans {
    pub fn len(&self) -> usize {
        self.keys.len()
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    pub fn get(&self, key: &ReferenceContext) -> Option<&AlignmentSpan> {
        self.spans.get(key)
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&ReferenceContext, &AlignmentSpan)> {
        self.keys.iter().map(|key| (key, &self.spans[key]))
    }
}

// HashMap.merge prepends ordinary keys, but switches to a red-black tree for
// long chains. Tree insertion also splices each key after its parent in the
// encounter list and moves the new root to the front. Keep this ordering
// separate from the map used to accumulate the actual alignment spans.
const NO_NODE: usize = usize::MAX;

#[derive(Clone, Copy)]
struct SpanBin {
    head: usize,
    count: usize,
    tree: bool,
}

impl SpanBin {
    const EMPTY: Self = Self {
        head: NO_NODE,
        count: 0,
        tree: false,
    };
}

struct SpanNode {
    key: ReferenceContext,
    hash: i32,
    previous: usize,
    next: usize,
    parent: usize,
    children: [usize; 2],
    red: bool,
}

struct SpanOrder {
    bins: Vec<SpanBin>,
    nodes: Vec<SpanNode>,
}

impl SpanOrder {
    fn new() -> Self {
        Self {
            bins: vec![SpanBin::EMPTY; 16],
            nodes: Vec::new(),
        }
    }

    fn before_merge(&mut self) {
        // The load-factor check precedes lookup, even for a duplicate key.
        if self.nodes.len() > self.bins.len() / 4 * 3 {
            self.resize();
        }
    }

    fn insert(&mut self, key: ReferenceContext) {
        let code = key.hashCode();
        let hash = code ^ ((code as u32 >> 16) as i32);
        let slot = (hash as usize) & (self.bins.len() - 1);
        let node = self.nodes.len();
        self.nodes.push(SpanNode {
            key,
            hash,
            previous: NO_NODE,
            next: NO_NODE,
            parent: NO_NODE,
            children: [NO_NODE; 2],
            red: false,
        });
        let head = self.bins[slot].head;
        self.bins[slot].count += 1;
        if self.bins[slot].tree {
            let root = self.insert_tree(head, node, true);
            self.move_root(slot, root);
        } else {
            self.prepend(slot, node);
            // merge counts every non-matching node. Seven previous keys
            // trigger a resize or treeification on insertion of the eighth.
            if self.bins[slot].count >= 8 {
                if self.bins.len() < 64 {
                    self.resize();
                } else {
                    self.treeify(slot);
                }
            }
        }
    }

    fn prepend(&mut self, slot: usize, node: usize) {
        let head = self.bins[slot].head;
        self.nodes[node].previous = NO_NODE;
        self.nodes[node].next = head;
        if head != NO_NODE {
            self.nodes[head].previous = node;
        }
        self.bins[slot].head = node;
    }

    fn move_root(&mut self, slot: usize, root: usize) {
        if self.bins[slot].head == root {
            return;
        }
        let previous = self.nodes[root].previous;
        let next = self.nodes[root].next;
        self.nodes[previous].next = next;
        if next != NO_NODE {
            self.nodes[next].previous = previous;
        }
        self.prepend(slot, root);
    }

    fn resize(&mut self) {
        let capacity = self.bins.len();
        let old = std::mem::replace(&mut self.bins, vec![SpanBin::EMPTY; capacity * 2]);
        for (slot, bin) in old.into_iter().enumerate() {
            if bin.count == 0 {
                continue;
            }
            // Split by the newly significant bit. Preserve order within each
            // half, including the current root's place in the encounter list.
            let mut tails = [NO_NODE; 2];
            let mut i = bin.head;
            while i != NO_NODE {
                let next = self.nodes[i].next;
                let side = usize::from(self.nodes[i].hash as usize & capacity != 0);
                let dest = &mut self.bins[slot + side * capacity];
                self.nodes[i].next = NO_NODE;
                self.nodes[i].previous = tails[side];
                if tails[side] == NO_NODE {
                    dest.head = i;
                } else {
                    self.nodes[tails[side]].next = i;
                }
                dest.count += 1;
                tails[side] = i;
                i = next;
            }
            if bin.tree {
                let split = !tails.contains(&NO_NODE);
                for dest in [slot, slot + capacity] {
                    if self.bins[dest].count > 6 {
                        if split {
                            self.treeify(dest);
                        } else {
                            // No redistribution. Keep the existing tree shape.
                            self.bins[dest].tree = true;
                        }
                    }
                }
            }
        }
    }

    fn treeify(&mut self, slot: usize) {
        self.bins[slot].tree = true;
        let mut root = NO_NODE;
        let mut node = self.bins[slot].head;
        while node != NO_NODE {
            root = self.insert_tree(root, node, false);
            node = self.nodes[node].next;
        }
        self.move_root(slot, root);
    }

    fn insert_tree(&mut self, root: usize, node: usize, splice: bool) -> usize {
        self.nodes[node].parent = NO_NODE;
        self.nodes[node].children = [NO_NODE; 2];
        self.nodes[node].red = root != NO_NODE;
        if root == NO_NODE {
            return node;
        }
        // ReferenceContext implements Comparable by integer reference ID.
        // HashMap compares signed spread hashes before comparing the keys.
        let key = (self.nodes[node].hash, self.nodes[node].key);
        let mut parent = root;
        loop {
            let current = &self.nodes[parent];
            let side = usize::from(key > (current.hash, current.key));
            let child = current.children[side];
            if child == NO_NODE {
                self.nodes[parent].children[side] = node;
                break;
            }
            parent = child;
        }
        self.nodes[node].parent = parent;
        if splice {
            let next = self.nodes[parent].next;
            self.nodes[parent].next = node;
            self.nodes[node].previous = parent;
            self.nodes[node].next = next;
            if next != NO_NODE {
                self.nodes[next].previous = node;
            }
        }
        self.balance(root, node)
    }

    fn balance(&mut self, mut root: usize, mut node: usize) -> usize {
        loop {
            let parent = self.nodes[node].parent;
            if parent == NO_NODE || !self.nodes[parent].red {
                break;
            }
            let grand = self.nodes[parent].parent;
            let side = usize::from(self.nodes[grand].children[1] == parent);
            let uncle = self.nodes[grand].children[1 - side];
            if uncle != NO_NODE && self.nodes[uncle].red {
                self.nodes[parent].red = false;
                self.nodes[uncle].red = false;
                self.nodes[grand].red = true;
                node = grand;
                continue;
            }
            let middle = if self.nodes[parent].children[side] == node {
                parent
            } else {
                self.promote(&mut root, parent, 1 - side);
                node
            };
            self.nodes[middle].red = false;
            self.nodes[grand].red = true;
            self.promote(&mut root, grand, side);
            break;
        }
        self.nodes[root].red = false;
        root
    }

    // Promote one child above its parent, preserving in-order traversal.
    fn promote(&mut self, root: &mut usize, parent: usize, side: usize) {
        let child = self.nodes[parent].children[side];
        let middle = self.nodes[child].children[1 - side];
        let grand = self.nodes[parent].parent;
        self.nodes[parent].children[side] = middle;
        if middle != NO_NODE {
            self.nodes[middle].parent = parent;
        }
        self.nodes[child].parent = grand;
        if grand == NO_NODE {
            *root = child;
        } else {
            let old = usize::from(self.nodes[grand].children[1] == parent);
            self.nodes[grand].children[old] = child;
        }
        self.nodes[child].children[1 - side] = parent;
        self.nodes[parent].parent = child;
    }

    fn into_keys(self) -> Vec<ReferenceContext> {
        let mut keys = Vec::with_capacity(self.nodes.len());
        for bin in self.bins {
            let mut i = bin.head;
            while i != NO_NODE {
                keys.push(self.nodes[i].key);
                i = self.nodes[i].next;
            }
        }
        keys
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
fn invalid(reason: impl ToString) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, reason.to_string())
}
fn argument(reason: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, reason.into())
}
