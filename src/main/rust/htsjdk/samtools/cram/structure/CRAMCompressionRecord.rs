/*
 * Copyright (c) 2019 The Broad Institute
 *
 * Permission is hereby granted, free of charge, to any person
 * obtaining a copy of this software and associated documentation
 * files (the "Software"), to deal in the Software without
 * restriction, including without limitation the rights to use,
 * copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following
 * conditions:
 *
 * The above copyright notice and this permission notice shall be
 * included in all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
 * EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
 * OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
 * NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
 * HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
 * WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR
 * THE USE OR OTHER DEALINGS IN THE SOFTWARE.
 */

//! One CRAM compression record before or after slice normalization.
//! Segment links use positions in a record slice. They do not own their targets.
//! Quality and base buffers share in-place edits with SAM records as in HTSJDK.
#![allow(non_snake_case)]
use super::{
    cram_record_read_features::{arraycopy, bases_equal, normalize},
    AlignmentContext, CRAMEncodingStrategy, CRAMReadFeature as Feature,
    CRAMRecordReadFeatures as Features, ReadTag, SubstitutionMatrix,
};
use crate::htsjdk::samtools::{
    cram::{
        build::CRAMReferenceRegion,
        common::{CRAMVersion, CramVersions, MutableInt},
    },
    util::TupleElement,
    Cigar, CigarOperator as Op, RecordBytes, SAMFileHeader, SAMFlag as Flag, SAMRecord,
    SAMRecordBufferMut, SAMTag, SAMTagValue as Value,
};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug)]
pub struct CRAMCompressionRecord {
    reference_index: i32,
    alignment_start: i32,
    alignment_end: i32,
    read_length: i32,
    features: Features,
    mapping_quality: i32,
    group: i32,
    tags: Option<Vec<ReadTag>>,
    index: i64,
    bam_flags: i32,
    cram_flags: i32,
    template_size: i32,
    name: Option<String>,
    bases: Arc<RecordBytes>,
    qualities: Arc<RecordBytes>,
    cached_cigar: Option<Cigar>,
    tag_ids: Option<Arc<Mutex<MutableInt>>>,
    mate_flags: i32,
    mate_start: i32,
    mate_reference: i32,
    distance: i32,
    next: Option<usize>,
    previous: Option<usize>,
    normalized: bool,
}

impl CRAMCompressionRecord {
    pub const CF_QS_PRESERVED_AS_ARRAY: i32 = 1;
    pub const CF_DETACHED: i32 = 2;
    pub const CF_HAS_MATE_DOWNSTREAM: i32 = 4;
    pub const CF_UNKNOWN_BASES: i32 = 8;
    pub const NO_READGROUP_ID: i32 = -1;
    pub const MISSING_QUALITY_SCORE: i8 = -1;
    const DEFAULT_QUALITY_SCORE: u8 = b'?' - b'!';
    pub const MF_MATE_NEG_STRAND: i32 = 1;
    pub const MF_MATE_UNMAPPED: i32 = 2;

    /// Construct a raw record in the argument order used by the CRAM data-series reader.
    /// Null values and empty arrays have different validation rules.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        index: i64,
        bam_flags: i32,
        cram_flags: i32,
        name: Option<String>,
        read_length: i32,
        reference_index: i32,
        alignment_start: i32,
        template_size: i32,
        mapping_quality: i32,
        qualities: Option<Vec<u8>>,
        bases: Option<Vec<u8>>,
        tags: Option<Vec<ReadTag>>,
        features: Option<Vec<Feature>>,
        group: i32,
        mate_flags: i32,
        mate_reference: i32,
        mate_start: i32,
        distance: i32,
    ) -> Result<Self, String> {
        let qualities = qualities
            .ok_or("quality scores argument must be null or nonzero length cannot be null.")?;
        let bases = bases.ok_or("read bases argument cannot be null cannot be null.")?;
        if tags.as_ref().is_some_and(Vec::is_empty) {
            return Err("invalid read tag argument".into());
        }
        if features.as_ref().is_some_and(Vec::is_empty) {
            return Err("invalid read features argument".into());
        }
        if index < 0 {
            return Err("index must be >= 0".into());
        }
        let mut record = Self {
            index,
            bam_flags,
            cram_flags,
            name,
            read_length,
            reference_index,
            alignment_start,
            template_size,
            mapping_quality,
            qualities: RecordBytes::new(qualities),
            bases: RecordBytes::new(bases),
            tags,
            features: Features::fromReadFeatures(features.unwrap_or_default()),
            group,
            mate_flags,
            mate_reference,
            mate_start,
            distance,
            alignment_end: AlignmentContext::NO_ALIGNMENT_END,
            cached_cigar: None,
            tag_ids: Some(Arc::new(Mutex::new(MutableInt::new()))),
            next: None,
            previous: None,
            normalized: false,
        };
        if record.isPlaced() {
            record.alignment_end = record
                .features
                .getAlignmentEnd(alignment_start, read_length)?;
        }
        Ok(record)
    }

    /// Encode a SAM record as a detached CRAM record. A mapped record uses
    /// a complete reference contig starting at coordinate zero.
    pub fn fromSAMRecord<M>(
        version: &CRAMVersion,
        strategy: &CRAMEncodingStrategy<M>,
        record: &SAMRecord,
        reference: Option<&[u8]>,
        index: i64,
        group_ids: &HashMap<String, i32>,
    ) -> Result<Self, String> {
        if record.getHeader().is_none() {
            return Err("SAMRecord must have a valid header cannot be null.".into());
        }
        if index < 0 {
            return Err("sequential index must be >= 0".into());
        }
        let paired = record.getReadPairedFlag();
        let unmapped = record.getReadUnmappedFlag();
        let flags = record.getFlags();
        let reference_index = record.getReferenceIndex().map_err(message)?;
        let read_length = record.getReadLength();
        let alignment_start = record.getAlignmentStart();
        let original = record.getReadBases();
        let missing_sequence = original.is_none() || record.isNullSequenceSentinel();
        let bases = normalize(original.unwrap_or_default().to_vec())?;
        let (features, alignment_end) = if unmapped {
            (Features::new(), AlignmentContext::NO_ALIGNMENT_END)
        } else {
            // The Java constructor checks a boxed boolean for null. A missing
            // reference only fails when an aligned operator actually uses it.
            if reference.is_none()
                && record
                    .getCigar()
                    .map_err(message)?
                    .getCigarElements()
                    .iter()
                    .any(|ce| ce.getOperator().isAlignment() && ce.getLength() > 0)
            {
                return Err("Cannot read the array length because \"refBases\" is null".into());
            }
            let f = Features::fromSAMRecord(record, &bases, reference.unwrap_or_default())?;
            let end = f.getAlignmentEnd(alignment_start, read_length)?;
            (f, end)
        };
        let (mate_start, mate_reference) = if paired {
            (
                record.getMateAlignmentStart(),
                record.getMateReferenceIndex().map_err(message)?,
            )
        } else {
            (
                SAMRecord::NO_ALIGNMENT_START,
                SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX,
            )
        };
        // Java byte[].equals tests array identity. An empty array obtained
        // from deepCopy has the same contents as NULL_SEQUENCE but does not
        // set the unknown-bases bit.
        let v3 = version.compatibleWith(&CramVersions::CRAM_v3);
        if v3 && original.is_none() {
            return Err("Cannot invoke \"Object.equals(Object)\" because the return value of \"htsjdk.samtools.SAMRecord.getReadBases()\" is null".into());
        }

        let mut qualities = record.qualityBuffer().ok_or(
            "Cannot invoke \"Object.equals(Object)\" because \"this.qualityScores\" is null",
        )?;
        let missing_qualities = record.isNullQualitiesSentinel();
        let synthesize = missing_qualities && !features.getReadFeaturesList().is_empty();
        let preserve = !missing_qualities || synthesize;
        if synthesize {
            qualities = RecordBytes::from_array(vec![
                Self::MISSING_QUALITY_SCORE as u8;
                read_length as usize
            ]);
        }
        let group = if let Some(rg) = record.getReadGroup().map_err(message)? {
            *rg.getId().and_then(|id|group_ids.get(id)).ok_or("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"java.util.Map.get(Object)\" is null")?
        } else {
            Self::NO_READGROUP_ID
        };
        let mut strip_nm = !unmapped && !strategy.getStoreNM();
        let mut strip_md = !unmapped && !strategy.getStoreMD();
        if strip_nm || strip_md {
            if let (Some(r), Some(read)) = (reference, original) {
                let cigar = record.getCigar().map_err(message)?;
                if !cigar.isEmpty() && !read.is_empty() {
                    let (md, nm) = calculate_md_nm(cigar, read, r, alignment_start)?;
                    if strip_nm {
                        if let Some(v) = record.getAttribute(SAMTag::NM).map_err(message)? {
                            strip_nm = number(v)? == nm;
                        }
                    }
                    if strip_md {
                        if let Some(v) = record.getAttribute(SAMTag::MD).map_err(message)? {
                            strip_md = matches!(v,Value::String(s) if *s==md);
                        }
                    }
                }
            }
        }
        let attrs = record.getAttributes().map_err(message)?;
        let tags = if attrs.is_empty() {
            None
        } else {
            let mut out = Vec::with_capacity(attrs.len());
            for attribute in attrs {
                let key = attribute.tag.as_str();
                if key == "RG" || (strip_nm && key == "NM") || (strip_md && key == "MD") {
                    continue;
                }
                out.push(ReadTag::deriveTypeFromValue(key, attribute.value).map_err(message)?);
            }
            Some(out)
        };
        let mut out = Self {
            reference_index,
            alignment_start,
            alignment_end,
            read_length,
            features,
            mapping_quality: record.getMappingQuality(),
            group,
            tags,
            index,
            bam_flags: 0,
            cram_flags: Self::CF_DETACHED,
            template_size: record.getInferredInsertSize(),
            name: record.getReadName().map(str::to_owned),
            bases: if missing_sequence {
                RecordBytes::new(bases)
            } else {
                RecordBytes::from_array(bases)
            },
            qualities,
            cached_cigar: None,
            tag_ids: Some(Arc::new(Mutex::new(MutableInt::new()))),
            mate_flags: 0,
            mate_start,
            mate_reference,
            distance: -1,
            next: None,
            previous: None,
            normalized: false,
        };
        out.setMultiFragment(paired);
        out.setProperPair(paired && Flag::PROPER_PAIR.isSet(flags));
        out.setSegmentUnmapped(unmapped);
        out.setFirstSegment(paired && Flag::FIRST_OF_PAIR.isSet(flags));
        out.setLastSegment(paired && Flag::SECOND_OF_PAIR.isSet(flags));
        out.setNegativeStrand(Flag::READ_REVERSE_STRAND.isSet(flags));
        out.setSecondaryAlignment(Flag::SECONDARY_ALIGNMENT.isSet(flags));
        out.setSupplementary(Flag::SUPPLEMENTARY_ALIGNMENT.isSet(flags));
        out.setVendorFiltered(Flag::READ_FAILS_VENDOR_QUALITY_CHECK.isSet(flags));
        out.setDuplicate(Flag::DUPLICATE_READ.isSet(flags));
        if paired {
            out.setMateUnmapped(Flag::MATE_UNMAPPED.isSet(flags));
            out.setMateNegativeStrand(Flag::MATE_REVERSE_STRAND.isSet(flags));
        }
        out.setUnknownBases(v3 && missing_sequence);
        out.setForcePreserveQualityScores(preserve);
        Ok(out)
    }
    /// Borrow the fields that a normalized record would expose to a mismatch
    /// counter. Reject any case where conversion can still fail, so the caller
    /// can use toSAMRecord to obtain the original diagnostic in record order.
    pub fn tryAlignmentForMismatchCount<'a>(
        &'a self,
        header: &SAMFileHeader,
    ) -> Option<(&'a [u8], &'a Cigar, i32)> {
        use crate::htsjdk::samtools::SAMBinaryTagAndValue;
        if !self.normalized || self.isSegmentUnmapped() {
            return None;
        }
        let cigar = self.cached_cigar.as_ref()?;
        header
            .getSequenceByIndex(self.reference_index)?
            .sharedSequenceName()?;
        if self.isReadPaired() && self.mate_reference != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            header
                .getSequenceByIndex(self.mate_reference)?
                .sharedSequenceName()?;
        }
        for tag in self.tags.as_deref().unwrap_or_default() {
            SAMTag::makeBinaryTag(tag.getKey()).ok()?;
            if !SAMBinaryTagAndValue::isAllowedAttributeValue(tag.getValue()) {
                return None;
            }
        }
        if self.group != Self::NO_READGROUP_ID {
            header.getReadGroups().get(self.group as usize)?;
        }
        Some((self.getReadBases(), cigar, self.alignment_start))
    }

    pub fn toSAMRecord(
        &self,
        header: impl Into<Option<Arc<SAMFileHeader>>>,
    ) -> Result<SAMRecord, String> {
        let header = header
            .into()
            .ok_or("a valid sam header is required cannot be null.")?;
        if !self.normalized {
            return Err("record must be normalized to convert to SAMRecord".into());
        }
        let mut record = SAMRecord::new(header.clone());
        record.setReadName(self.getReadName());
        self.copyFlags(&mut record);
        record
            .setReferenceIndex(self.reference_index)
            .map_err(message)?;
        if self.reference_index == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            record.setAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
            record.setMappingQuality(SAMRecord::NO_MAPPING_QUALITY);
        } else {
            record.setAlignmentStart(self.alignment_start);
            record.setMappingQuality(self.mapping_quality);
        }
        if self.isSegmentUnmapped() {
            record.setCigarString(SAMRecord::NO_ALIGNMENT_CIGAR);
        } else {
            let cigar = match &self.cached_cigar {
                Some(c) => c.clone(),
                None => self.features.getCigarForReadFeatures(self.read_length)?,
            };
            record.setCigar(cigar);
        }
        if self.isReadPaired() {
            record
                .setMateReferenceIndex(self.mate_reference)
                .map_err(message)?;
            record.setMateAlignmentStart(self.mate_start.max(SAMRecord::NO_ALIGNMENT_START));
            record.setMateNegativeStrandFlag(self.isMateNegativeStrand());
            record.setMateUnmappedFlag(self.isMateUnmapped());
        } else {
            record
                .setMateReferenceIndex(SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX)
                .map_err(message)?;
            record.setMateAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
        }
        record.setInferredInsertSize(self.template_size);
        record.setSharedBuffers(self.bases.clone(), self.qualities.clone());
        if let Some(tags) = &self.tags {
            for tag in tags {
                record
                    .setAttribute(tag.getKey(), tag.getValue().clone())
                    .map_err(message)?;
            }
        }
        if self.group != Self::NO_READGROUP_ID {
            let groups = header.getReadGroups();
            let rg = groups
                .get(self.group as usize)
                .ok_or_else(|| bounds(self.group, groups.len()))?;
            record
                .setAttribute(SAMTag::RG, rg.getId().map(Value::from))
                .map_err(message)?;
        }
        Ok(record)
    }
    /// Assign the default name on a standalone record. For linked segments,
    /// use assignReadNameInSlice to propagate it to both immediate neighbors.
    pub fn assignReadName(&mut self) {
        if self.name.is_none() {
            self.name = Some(self.index.to_string());
        }
    }
    pub fn assignReadNameInSlice(records: &mut [Self], index: usize) -> Result<(), String> {
        let current = segment(records, index)?;
        if current.name.is_some() {
            return Ok(());
        }
        let links = [current.next, current.previous];
        for &i in links.iter().flatten() {
            segment(records, i)?;
        }
        records[index].assignReadName();
        for i in links.into_iter().flatten() {
            records[i].name = records[index].name.clone();
        }
        Ok(())
    }
    pub fn setIsNormalized(&mut self) {
        self.normalized = true;
    }
    pub fn isNormalized(&self) -> bool {
        self.normalized
    }

    pub fn resolveQualityScores(&mut self) -> Result<(), String> {
        if self.isForcePreserveQualityScores() {
            let missing = {
                let mut scores = RecordBytes::edit(&mut self.qualities);
                let mut missing = true;
                for q in scores.iter_mut() {
                    if *q == Self::MISSING_QUALITY_SCORE as u8 {
                        *q = Self::DEFAULT_QUALITY_SCORE;
                    } else {
                        missing = false;
                    }
                }
                missing
            };
            if missing {
                self.qualities = RecordBytes::new(Vec::new());
            }
        } else {
            let n = usize::try_from(self.read_length).map_err(|_| self.read_length.to_string())?;
            let mut scores = vec![Self::DEFAULT_QUALITY_SCORE; n];
            let mut missing = true;
            for f in self.getReadFeatures() {
                let p = f.getPosition().wrapping_sub(1);
                let q = match f {
                    Feature::BaseQualityScore(v) => v.getQualityScore(),
                    Feature::ReadBase(v) => v.getQualityScore(),
                    Feature::Scores(v) => {
                        let src=v.getScores().ok_or("Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.Scores.getScores()\" is null")?;
                        arraycopy(src, 0, &mut scores, p, src.len() as i32)?;
                        missing = false;
                        continue;
                    }
                    _ => continue,
                };
                *scores.get_mut(p as usize).ok_or_else(|| bounds(p, n))? = q as u8;
                missing = false;
            }
            self.qualities = if missing {
                Arc::default()
            } else {
                RecordBytes::from_array(scores)
            };
        }
        Ok(())
    }

    pub fn computeInsertSize(first: &Self, second: &Self) -> i32 {
        if first.isSegmentUnmapped()
            || second.isSegmentUnmapped()
            || first.reference_index != second.reference_index
        {
            return 0;
        }
        let left = first.alignment_start.min(second.alignment_start);
        let right = first.alignment_end.max(second.alignment_end);
        let magnitude = right.wrapping_sub(left).wrapping_add(1);
        if first.alignment_start < second.alignment_start
            || (first.alignment_start == second.alignment_start && first.isFirstSegment())
        {
            magnitude
        } else {
            magnitude.wrapping_neg()
        }
    }
    pub fn restoreReadBases(
        &mut self,
        region: Option<&CRAMReferenceRegion<'_>>,
        matrix: &SubstitutionMatrix,
    ) -> Result<(), String> {
        let bases = if self.isUnknownBases() || self.read_length == 0 {
            Vec::new()
        } else {
            Features::restoreReadBases(Some(self.getReadFeatures()),false,self.alignment_start,self.read_length,
                region.ok_or("Cannot invoke \"htsjdk.samtools.cram.build.CRAMReferenceRegion.getRegionStart()\" because \"cramReferenceRegion\" is null")?,matrix)?
        };
        self.bases = RecordBytes::new(bases);
        Ok(())
    }
    pub fn restoreBasesAndTags(
        &mut self,
        region: &CRAMReferenceRegion<'_>,
        matrix: &SubstitutionMatrix,
    ) -> Result<(), String> {
        // Only the last cF is consumed, even if duplicate tags were supplied.
        let mut suppressed = 0;
        if let Some(tags) = &mut self.tags {
            if let Some(i) = tags.iter().rposition(|t| t.getKey() == "cF") {
                suppressed = number(tags[i].getValue())?;
                tags.remove(i);
            }
        }
        let tags = self.getTags().unwrap_or_default();
        let need_md = suppressed & 1 == 0 && !tags.iter().any(|t| t.getKey() == "MD");
        let need_nm = suppressed & 2 == 0 && !tags.iter().any(|t| t.getKey() == "NM");
        let compute = (need_md || need_nm)
            && self.read_length > 0
            && region.getCurrentReferenceBases().is_some();
        let decoded = Features::restoreBasesAndTags(
            Some(self.getReadFeatures()),
            self.isUnknownBases(),
            self.alignment_start,
            self.read_length,
            region,
            matrix,
            compute,
        )?;
        self.bases = RecordBytes::new(decoded.readBases);
        self.cached_cigar = Some(decoded.cigar);
        if compute {
            let tags = self.tags.get_or_insert_with(|| Vec::with_capacity(2));
            if need_md {
                if let Some(md) = decoded.mdString {
                    tags.push(ReadTag::deriveTypeFromValue("MD", md).map_err(message)?);
                }
            }
            if need_nm && decoded.nmCount >= 0 {
                tags.push(ReadTag::deriveTypeFromValue("NM", decoded.nmCount).map_err(message)?);
            }
        }
        Ok(())
    }

    /// Walk the forward links. Java objects are represented by slice slots,
    /// independent of sequential index and records-to-next-fragment distance.
    pub fn restoreMateInfo(records: &mut [Self], first: usize) -> Result<(), String> {
        if segment(records, first)?.next.is_none() {
            return Ok(());
        }
        let mut current = first;
        let mut count = 0usize;
        while let Some(next) = records[current].next {
            if count == records.len() {
                return Err("Cycle in CRAM segment links".into());
            }
            Self::set_next_mate(records, current, next)?;
            current = next;
            count += 1;
        }
        Self::set_next_mate(records, current, first)?;
        let length = Self::computeInsertSize(&records[first], &records[current]);
        records[first].template_size = length;
        records[current].template_size = length.wrapping_neg();
        Ok(())
    }
    fn set_next_mate(records: &mut [Self], index: usize, next: usize) -> Result<(), String> {
        let mate = segment(records, next)?;
        let reference = mate.reference_index;
        let start = if reference == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            SAMRecord::NO_ALIGNMENT_START
        } else {
            mate.alignment_start
        };
        let unmapped = mate.isSegmentUnmapped();
        let reverse = mate.isNegativeStrand();
        let current = &mut records[index];
        current.mate_reference = reference;
        current.mate_start = start;
        current.setMateUnmapped(unmapped);
        current.setMateNegativeStrand(reverse);
        Ok(())
    }
    pub fn setToDetachedState(&mut self) {
        self.setDetached(true);
        self.setHasMateDownStream(false);
        self.distance = -1;
    }
    pub fn setRecordsToNextFragment(&mut self, distance: i32) {
        self.distance = distance;
    }
    pub fn isPlaced(&self) -> bool {
        self.isPlacedWithWarning(|warning| eprintln!("{warning}"))
    }
    pub fn isPlacedWithWarning(&self, warn: impl FnOnce(&str)) -> bool {
        let placed = self.alignment_start != SAMRecord::NO_ALIGNMENT_START;
        let reason = if placed && self.reference_index == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            Some("has an valid alignment start but not a valid reference index.")
        } else if !placed && !self.isSegmentUnmapped() {
            Some("appears to be mapped but does not have a valid alignment start.")
        } else {
            None
        };
        if let Some(reason) = reason {
            warn(&format!(
                "CRAMRecord [htsjdk.samtools.cram.structure.CRAMCompressionRecord@{:x}] {reason}",
                self.hashCode() as u32
            ));
        }
        placed
    }

    pub fn getReadName(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn getAlignmentStart(&self) -> i32 {
        self.alignment_start
    }
    pub fn getReadLength(&self) -> i32 {
        self.read_length
    }
    pub fn getReadBases(&self) -> &[u8] {
        RecordBytes::current(&self.bases)
    }
    pub fn getReadBasesMut(&mut self) -> SAMRecordBufferMut<'_> {
        RecordBytes::edit(&mut self.bases)
    }
    pub fn getQualityScores(&self) -> &[u8] {
        RecordBytes::current(&self.qualities)
    }
    pub fn getQualityScoresMut(&mut self) -> SAMRecordBufferMut<'_> {
        RecordBytes::edit(&mut self.qualities)
    }
    pub fn getMappingQuality(&self) -> i32 {
        self.mapping_quality
    }
    pub fn getReferenceIndex(&self) -> i32 {
        self.reference_index
    }
    pub fn getTemplateSize(&self) -> i32 {
        self.template_size
    }
    pub fn getTags(&self) -> Option<&[ReadTag]> {
        self.tags.as_deref()
    }
    pub fn getTagsMut(&mut self) -> Option<&mut Vec<ReadTag>> {
        self.tags.as_mut()
    }
    pub fn getRecordsToNextFragment(&self) -> i32 {
        self.distance
    }
    pub fn getReadFeatures(&self) -> &[Feature] {
        self.features.getReadFeaturesList()
    }
    pub fn getReadFeaturesMut(&mut self) -> &mut Vec<Feature> {
        self.features.getReadFeaturesListMut()
    }
    pub fn getReadGroupID(&self) -> i32 {
        self.group
    }
    pub fn getBAMFlags(&self) -> i32 {
        self.bam_flags
    }
    pub fn getMateReferenceIndex(&self) -> i32 {
        self.mate_reference
    }
    pub fn getMateAlignmentStart(&self) -> i32 {
        self.mate_start
    }
    pub fn setTagIdsIndex(&mut self, value: impl Into<Option<Arc<Mutex<MutableInt>>>>) {
        self.tag_ids = value.into();
    }
    pub fn getTagIdsIndex(&self) -> Option<&Arc<Mutex<MutableInt>>> {
        self.tag_ids.as_ref()
    }
    pub fn getMateFlags(&self) -> i32 {
        self.mate_flags & 0xff
    }
    pub fn getCRAMFlags(&self) -> i32 {
        self.cram_flags & 0xff
    }
    pub fn getAlignmentEnd(&self) -> i32 {
        self.alignment_end
    }
    pub fn getSequentialIndex(&self) -> i64 {
        self.index
    }
    pub fn getNextSegment(&self) -> Option<usize> {
        self.next
    }
    pub fn setNextSegment(&mut self, next: Option<usize>) {
        self.next = next;
    }
    pub fn getPreviousSegment(&self) -> Option<usize> {
        self.previous
    }
    pub fn setPreviousSegment(&mut self, previous: Option<usize>) {
        self.previous = previous;
    }

    pub fn isSecondaryAlignment(&self) -> bool {
        Flag::SECONDARY_ALIGNMENT.isSet(self.bam_flags)
    }
    pub fn isHasMateDownStream(&self) -> bool {
        Self::isHasMateDownStreamFlags(self.cram_flags)
    }
    pub const fn isHasMateDownStreamFlags(flags: i32) -> bool {
        flags & Self::CF_HAS_MATE_DOWNSTREAM != 0
    }
    pub fn isDetached(&self) -> bool {
        Self::isDetachedFlags(self.cram_flags)
    }
    pub const fn isDetachedFlags(flags: i32) -> bool {
        flags & Self::CF_DETACHED != 0
    }
    pub fn isForcePreserveQualityScores(&self) -> bool {
        Self::isForcePreserveQualityScoresFlags(self.cram_flags)
    }
    pub const fn isForcePreserveQualityScoresFlags(flags: i32) -> bool {
        flags & Self::CF_QS_PRESERVED_AS_ARRAY != 0
    }
    pub fn isUnknownBases(&self) -> bool {
        Self::isUnknownBasesFlags(self.cram_flags)
    }
    pub const fn isUnknownBasesFlags(flags: i32) -> bool {
        flags & Self::CF_UNKNOWN_BASES != 0
    }
    pub fn isReadPaired(&self) -> bool {
        Flag::READ_PAIRED.isSet(self.bam_flags)
    }
    pub fn isSegmentUnmapped(&self) -> bool {
        Self::isSegmentUnmappedFlags(self.bam_flags)
    }
    pub const fn isSegmentUnmappedFlags(flags: i32) -> bool {
        Flag::READ_UNMAPPED.isSet(flags)
    }
    pub fn isFirstSegment(&self) -> bool {
        Flag::FIRST_OF_PAIR.isSet(self.bam_flags)
    }
    pub fn isLastSegment(&self) -> bool {
        Flag::SECOND_OF_PAIR.isSet(self.bam_flags)
    }
    pub fn setHasMateDownStream(&mut self, value: bool) {
        flag(&mut self.cram_flags, Self::CF_HAS_MATE_DOWNSTREAM, value);
    }
    pub fn setDetached(&mut self, value: bool) {
        flag(&mut self.cram_flags, Self::CF_DETACHED, value);
    }
    pub fn isSupplementary(&self) -> bool {
        Flag::SUPPLEMENTARY_ALIGNMENT.isSet(self.bam_flags)
    }
    fn setSecondaryAlignment(&mut self, value: bool) {
        flag(
            &mut self.bam_flags,
            Flag::SECONDARY_ALIGNMENT.intValue(),
            value,
        );
    }
    fn setMultiFragment(&mut self, value: bool) {
        flag(&mut self.bam_flags, Flag::READ_PAIRED.intValue(), value);
    }
    fn setSegmentUnmapped(&mut self, value: bool) {
        flag(&mut self.bam_flags, Flag::READ_UNMAPPED.intValue(), value);
    }
    fn setFirstSegment(&mut self, value: bool) {
        flag(&mut self.bam_flags, Flag::FIRST_OF_PAIR.intValue(), value);
    }
    fn setLastSegment(&mut self, value: bool) {
        flag(&mut self.bam_flags, Flag::SECOND_OF_PAIR.intValue(), value);
    }
    fn isVendorFiltered(&self) -> bool {
        Flag::READ_FAILS_VENDOR_QUALITY_CHECK.isSet(self.bam_flags)
    }
    fn setVendorFiltered(&mut self, value: bool) {
        flag(
            &mut self.bam_flags,
            Flag::READ_FAILS_VENDOR_QUALITY_CHECK.intValue(),
            value,
        );
    }
    fn isProperPair(&self) -> bool {
        Flag::PROPER_PAIR.isSet(self.bam_flags)
    }
    fn setProperPair(&mut self, value: bool) {
        flag(&mut self.bam_flags, Flag::PROPER_PAIR.intValue(), value);
    }
    fn isDuplicate(&self) -> bool {
        Flag::DUPLICATE_READ.isSet(self.bam_flags)
    }
    fn setDuplicate(&mut self, value: bool) {
        flag(&mut self.bam_flags, Flag::DUPLICATE_READ.intValue(), value);
    }
    fn isNegativeStrand(&self) -> bool {
        Flag::READ_REVERSE_STRAND.isSet(self.bam_flags)
    }
    fn setNegativeStrand(&mut self, value: bool) {
        flag(
            &mut self.bam_flags,
            Flag::READ_REVERSE_STRAND.intValue(),
            value,
        );
    }
    fn setSupplementary(&mut self, value: bool) {
        flag(
            &mut self.bam_flags,
            Flag::SUPPLEMENTARY_ALIGNMENT.intValue(),
            value,
        );
    }

    // Read mate flags from MF. Updates must also keep the redundant BAM bits
    // in sync when the mate is reconstructed from another segment.
    fn isMateUnmapped(&self) -> bool {
        self.mate_flags & Self::MF_MATE_UNMAPPED != 0
    }
    fn setMateUnmapped(&mut self, value: bool) {
        flag(&mut self.mate_flags, Self::MF_MATE_UNMAPPED, value);
        flag(&mut self.bam_flags, Flag::MATE_UNMAPPED.intValue(), value);
    }
    fn isMateNegativeStrand(&self) -> bool {
        self.mate_flags & Self::MF_MATE_NEG_STRAND != 0
    }
    fn setMateNegativeStrand(&mut self, value: bool) {
        flag(&mut self.mate_flags, Self::MF_MATE_NEG_STRAND, value);
        flag(
            &mut self.bam_flags,
            Flag::MATE_REVERSE_STRAND.intValue(),
            value,
        );
    }
    fn setUnknownBases(&mut self, value: bool) {
        flag(&mut self.cram_flags, Self::CF_UNKNOWN_BASES, value);
    }
    fn setForcePreserveQualityScores(&mut self, value: bool) {
        flag(&mut self.cram_flags, Self::CF_QS_PRESERVED_AS_ARRAY, value);
    }
    fn copyFlags(&self, record: &mut SAMRecord) {
        record.setReadPairedFlag(self.isReadPaired());
        record.setProperPairFlag(self.isProperPair());
        record.setReadUnmappedFlag(self.isSegmentUnmapped());
        record.setReadNegativeStrandFlag(self.isNegativeStrand());
        record.setFirstOfPairFlag(self.isFirstSegment());
        record.setSecondOfPairFlag(self.isLastSegment());
        record.setSecondaryAlignment(self.isSecondaryAlignment());
        record.setReadFailsVendorQualityCheckFlag(self.isVendorFiltered());
        record.setDuplicateReadFlag(self.isDuplicate());
        record.setSupplementaryAlignmentFlag(self.isSupplementary());
    }

    fn tag_index(&self) -> Option<i32> {
        self.tag_ids
            .as_ref()
            .map(|n| n.lock().unwrap_or_else(|e| e.into_inner()).value)
    }

    // Java equality omits the sequential index and compares only the low
    // eight bits of both CRAM and mate flags. hashCode uses the full CRAM flags.
    fn same_fields(&self, other: &Self) -> bool {
        self.alignment_start == other.alignment_start
            && self.read_length == other.read_length
            && self.alignment_end == other.alignment_end
            && self.reference_index == other.reference_index
            && self.mapping_quality == other.mapping_quality
            && self.group == other.group
            && self.bam_flags == other.bam_flags
            && self.getCRAMFlags() == other.getCRAMFlags()
            && self.template_size == other.template_size
            && self.getMateFlags() == other.getMateFlags()
            && self.mate_start == other.mate_start
            && self.mate_reference == other.mate_reference
            && self.distance == other.distance
            && self.features.equals(&other.features)
            && self.tags == other.tags
            && self.name == other.name
            && self.getReadBases() == other.getReadBases()
            && self.getQualityScores() == other.getQualityScores()
            && self.tag_index() == other.tag_index()
    }
    /// Individual records compare their link slots. Use equalsInSlices to
    /// compare linked records across independent slices.
    pub fn equals<'a>(&self, other: impl Into<Option<&'a Self>>) -> bool {
        other.into().is_some_and(|o| {
            self.same_fields(o) && self.next == o.next && self.previous == o.previous
        })
    }
    pub fn equalsInSlices(
        left: &[Self],
        a: usize,
        right: &[Self],
        b: usize,
    ) -> Result<bool, String> {
        let mut seen = HashSet::new();
        let mut pending = vec![(a, b)];
        while let Some((a, b)) = pending.pop() {
            if !seen.insert((a, b)) {
                continue;
            }
            let first = segment(left, a)?;
            let second = segment(right, b)?;
            if !first.same_fields(second) {
                return Ok(false);
            }
            for (l, r) in [(first.next, second.next), (first.previous, second.previous)] {
                match (l, r) {
                    (Some(x), Some(y)) => pending.push((x, y)),
                    (None, None) => (),
                    _ => return Ok(false),
                }
            }
        }
        Ok(true)
    }
    fn hash_with_links(&self, next: i32, previous: i32) -> i32 {
        let tags = self.getTags().map_or(0, |tags| {
            tags.iter().fold(1i32, |h, t| combine(h, t.hashCode()))
        });
        [
            self.read_length,
            self.features.hashCode(),
            self.alignment_end,
            self.reference_index,
            self.mapping_quality,
            self.group,
            tags,
            self.index.javaHashCode(),
            self.bam_flags,
            self.cram_flags,
            self.template_size,
            self.name.javaHashCode(),
            byte_hash(self.getReadBases()),
            byte_hash(self.getQualityScores()),
            self.tag_index().unwrap_or_default(),
            self.getMateFlags(),
            self.mate_start,
            self.mate_reference,
            self.distance,
            next,
            previous,
        ]
        .into_iter()
        .fold(self.alignment_start, combine)
    }
    /// Hash the individual record. For linked segments hashCodeInSlice
    /// includes the Java hashes of both neighbors.
    pub fn hashCode(&self) -> i32 {
        self.hash_with_links(0, 0)
    }
    /// Avoid unbounded recursion on a cyclic segment graph.
    pub fn hashCodeInSlice(records: &[Self], index: usize) -> Result<i32, String> {
        let mut active = HashSet::new();
        let mut hashes = HashMap::new();
        let mut stack = vec![(index, false)];
        while let Some((i, done)) = stack.pop() {
            if hashes.contains_key(&i) {
                continue;
            }
            let rec = segment(records, i)?;
            if done {
                let next = rec.next.map_or(0, |j| hashes[&j]);
                let previous = rec.previous.map_or(0, |j| hashes[&j]);
                hashes.insert(i, rec.hash_with_links(next, previous));
                active.remove(&i);
            } else {
                if !active.insert(i) {
                    return Err("Cycle in CRAM segment links".into());
                }
                stack.push((i, true));
                for j in [rec.previous, rec.next].into_iter().flatten() {
                    stack.push((j, false));
                }
            }
        }
        Ok(hashes[&index])
    }
}
fn flag(flags: &mut i32, mask: i32, set: bool) {
    if set {
        *flags |= mask;
    } else {
        *flags &= !mask;
    }
}
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn bounds(index: i32, len: usize) -> String {
    format!("Index {index} out of bounds for length {len}")
}
fn segment(
    records: &[CRAMCompressionRecord],
    index: usize,
) -> Result<&CRAMCompressionRecord, String> {
    records
        .get(index)
        .ok_or_else(|| format!("Index {index} out of bounds for length {}", records.len()))
}
fn combine(h: i32, x: i32) -> i32 {
    h.wrapping_mul(31).wrapping_add(x)
}
fn byte_hash(bytes: &[u8]) -> i32 {
    bytes.iter().fold(1, |h, &b| combine(h, i32::from(b as i8)))
}
fn number(v: &Value) -> Result<i32, String> {
    match v {
        Value::Float(n)=>Ok(*n as i32),
        _=>v.asInteger().map(|n|n as i32).ok_or_else(||{
            let name=v.className();
            format!("class {name} cannot be cast to class java.lang.Number ({name} and java.lang.Number are in module java.base of loader 'bootstrap')")
        }),
    }
}

// The SAM-side calculation checks stored MD/NM before they can be dropped.
// In particular, a deletion cut short by the end of the reference contributes
// a partial MD token but no edit count. Fused read restoration is different.
fn calculate_md_nm(
    cigar: &Cigar,
    read: &[u8],
    reference: &[u8],
    start: i32,
) -> Result<(String, i32), String> {
    let mut rp = start.wrapping_sub(1);
    let mut pos = 0i32;
    let mut count = 0i32;
    let mut edits = 0i32;
    let mut md = String::new();
    'blocks: for elem in cigar.getCigarElements() {
        let n = elem.getLength();
        match elem.getOperator() {
            Op::M | Op::EQ | Op::X => {
                for _ in 0..n {
                    if rp >= reference.len() as i32 {
                        break 'blocks;
                    }
                    let b = *read
                        .get(pos as usize)
                        .ok_or_else(|| bounds(pos, read.len()))?;
                    let raw = *reference
                        .get(rp as usize)
                        .ok_or_else(|| bounds(rp, reference.len()))?;
                    for symbol in [b, raw] {
                        if symbol >= 127 {
                            return Err(bounds(i32::from(symbol as i8), 127));
                        }
                    }
                    if bases_equal(b, raw) || b == 0 {
                        count = count.wrapping_add(1);
                    } else {
                        let _ = write!(md, "{count}{}", char::from(raw));
                        count = 0;
                        edits = edits.wrapping_add(1);
                    }
                    pos = pos.wrapping_add(1);
                    rp = rp.wrapping_add(1);
                }
            }
            Op::D => {
                let _ = write!(md, "{count}^");
                count = 0;
                for _ in 0..n {
                    if rp >= reference.len() as i32 {
                        break 'blocks;
                    }
                    let raw = *reference
                        .get(rp as usize)
                        .ok_or_else(|| bounds(rp, reference.len()))?;
                    if raw == 0 {
                        break 'blocks;
                    }
                    if raw >= 128 {
                        return Err(format!(
                            "Not a valid Unicode code point: 0x{:X}",
                            i32::from(raw as i8)
                        ));
                    }
                    md.push(char::from(raw));
                    rp = rp.wrapping_add(1);
                }
                edits = edits.wrapping_add(n);
            }
            Op::I | Op::S => {
                pos = pos.wrapping_add(n);
                if elem.getOperator() == Op::I {
                    edits = edits.wrapping_add(n);
                }
            }
            Op::N => rp = rp.wrapping_add(n),
            Op::H | Op::P => (),
        }
    }
    let _ = write!(md, "{count}");
    Ok((md, edits))
}
impl super::CodecRecord for CRAMCompressionRecord {
    fn getCRAMFlags(&self) -> i32 {
        Self::getCRAMFlags(self)
    }
    fn getReadLength(&self) -> i32 {
        Self::getReadLength(self)
    }
    fn getBAMFlags(&self) -> i32 {
        Self::getBAMFlags(self)
    }
}
