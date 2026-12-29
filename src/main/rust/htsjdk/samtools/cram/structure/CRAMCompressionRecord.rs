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
    cram_record_read_features::{arraycopy, bases_equal, bounds, exact_run, normalize},
    AlignmentContext, CRAMEncodingStrategy, CRAMReadFeature as Feature,
    CRAMRecordReadFeatures as Features, ReadTag, SubstitutionMatrix,
};
use crate::htsjdk::samtools::util::hash_step;
use crate::htsjdk::samtools::{
    cram::{
        build::CRAMReferenceRegion,
        common::{CRAMVersion, CramVersions, MutableInt},
        thrown,
    },
    util::{Log, TupleElement},
    Cigar, CigarOperator as Op, RecordBytes, SAMAttributeError, SAMException, SAMFileHeader,
    SAMFlag as Flag, SAMRecord, SAMRecordBufferMut, SAMRecordError, SAMTag, SAMTagValue as Value,
};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    io::{self, ErrorKind},
    sync::{Arc, Mutex, OnceLock},
};

/// Why a SAM record has no CRAM record. An error of the record keeps its class.
#[derive(Debug)]
pub enum CRAMConversionError {
    Record(SAMRecordError),
    Thrown(SAMException),
    Message(String),
}
impl std::error::Error for CRAMConversionError {}
impl std::fmt::Display for CRAMConversionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Record(error) => error.fmt(f),
            Self::Thrown(error) => error.fmt(f),
            Self::Message(text) => f.write_str(text),
        }
    }
}
impl From<SAMRecordError> for CRAMConversionError {
    fn from(error: SAMRecordError) -> Self {
        Self::Record(error)
    }
}
impl From<SAMAttributeError> for CRAMConversionError {
    fn from(error: SAMAttributeError) -> Self {
        Self::Record(error.into())
    }
}
impl From<io::Error> for CRAMConversionError {
    fn from(error: io::Error) -> Self {
        match error.downcast() {
            Ok(error) => Self::Thrown(error),
            Err(error) => Self::Message(error.to_string()),
        }
    }
}
impl From<String> for CRAMConversionError {
    fn from(text: String) -> Self {
        Self::Message(text)
    }
}
impl From<&str> for CRAMConversionError {
    fn from(text: &str) -> Self {
        Self::Message(text.to_owned())
    }
}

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
    tag_ids: TagIds,
    mate_flags: i32,
    mate_start: i32,
    mate_reference: i32,
    distance: i32,
    next: Option<usize>,
    previous: Option<usize>,
    normalized: bool,
}

// Equivalence: EQH-CRAM-RECORDS
/// The index of the tags, which a new record has. It is made when somebody asks for it, because
/// only a writer does.
#[derive(Debug, Default)]
struct TagIds(OnceLock<Option<Arc<Mutex<MutableInt>>>>);
impl TagIds {
    fn get(&self) -> Option<&Arc<Mutex<MutableInt>>> {
        self.0.get_or_init(|| Some(Arc::default())).as_ref()
    }
}
impl Clone for TagIds {
    fn clone(&self) -> Self {
        Self(OnceLock::from(self.get().cloned()))
    }
}

const PAIRED_BITS: i32 =
    Flag::PROPER_PAIR.intValue() | Flag::FIRST_OF_PAIR.intValue() | Flag::SECOND_OF_PAIR.intValue();
const MATE_BITS: i32 = Flag::MATE_UNMAPPED.intValue() | Flag::MATE_REVERSE_STRAND.intValue();
const COPIED_BITS: i32 = Flag::READ_PAIRED.intValue()
    | Flag::READ_UNMAPPED.intValue()
    | Flag::READ_REVERSE_STRAND.intValue()
    | Flag::SECONDARY_ALIGNMENT.intValue()
    | Flag::READ_FAILS_VENDOR_QUALITY_CHECK.intValue()
    | Flag::DUPLICATE_READ.intValue()
    | Flag::SUPPLEMENTARY_ALIGNMENT.intValue();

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
    ) -> io::Result<Self> {
        let qualities = qualities.ok_or_else(|| {
            argument("quality scores argument must be null or nonzero length cannot be null.")
        })?;
        let bases =
            bases.ok_or_else(|| argument("read bases argument cannot be null cannot be null."))?;
        if tags.as_ref().is_some_and(Vec::is_empty) {
            return Err(argument("invalid read tag argument"));
        }
        if features.as_ref().is_some_and(Vec::is_empty) {
            return Err(argument("invalid read features argument"));
        }
        if index < 0 {
            return Err(argument("index must be >= 0"));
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
            tag_ids: TagIds::default(),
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

    // Equivalence: EQH-CRAM-TAGS
    /// Encode a SAM record as a detached CRAM record. A mapped record uses
    /// a complete reference contig starting at coordinate zero.
    pub fn fromSAMRecord<M>(
        version: &CRAMVersion,
        strategy: &CRAMEncodingStrategy<M>,
        record: &SAMRecord,
        reference: Option<&[u8]>,
        index: i64,
        group_ids: &HashMap<String, i32>,
    ) -> Result<Self, CRAMConversionError> {
        Self::from_window(
            version,
            strategy,
            record,
            reference,
            index,
            group_ids,
            record.getAlignmentStart(),
        )
    }

    // Equivalence: EQH-CRAM-PIECES, EQH-CRAM-STAGING
    /// Only the two comparisons use coordinates relative to the window.
    pub(crate) fn from_window<M>(
        version: &CRAMVersion,
        strategy: &CRAMEncodingStrategy<M>,
        record: &SAMRecord,
        reference: Option<&[u8]>,
        index: i64,
        group_ids: &HashMap<String, i32>,
        comparison_start: i32,
    ) -> Result<Self, CRAMConversionError> {
        if record.getHeader().is_none() {
            return Err(argument("SAMRecord must have a valid header cannot be null.").into());
        }
        if index < 0 {
            return Err(argument("sequential index must be >= 0").into());
        }
        let paired = record.getReadPairedFlag();
        let unmapped = record.getReadUnmappedFlag();
        let flags = record.getFlags();
        let bam_flags = flags & (COPIED_BITS | if paired { PAIRED_BITS | MATE_BITS } else { 0 });
        let mut cram_flags = Self::CF_DETACHED;
        // The name comes first: of several damaged fields, it is the one reported.
        let name = record.tryGetReadName()?.map(str::to_owned);
        let reference_index = record.getReferenceIndex()?;
        let read_length = record.getReadLength();
        let alignment_start = record.getAlignmentStart();
        let original = record.tryGetReadBases()?;
        let missing_sequence = original.is_none() || record.isNullSequenceSentinel();
        let bases = normalize(original.unwrap_or_default().to_vec())?;
        let (features, alignment_end) = if unmapped {
            (Features::new(), AlignmentContext::NO_ALIGNMENT_END)
        } else {
            // The Java constructor checks a boxed boolean for null. A missing
            // reference only fails when an aligned operator actually uses it.
            if reference.is_none()
                && record
                    .getCigar()?
                    .getCigarElements()
                    .iter()
                    .any(|ce| ce.getOperator().isAlignment() && ce.getLength() > 0)
            {
                let text = "Cannot read the array length because \"refBases\" is null";
                return Err(SAMRecordError::NullPointer(text.into()).into());
            }
            let f = Features::from_window(
                record,
                &bases,
                reference.unwrap_or_default(),
                comparison_start,
            )?;
            let end = f.getAlignmentEnd(alignment_start, read_length)?;
            (f, end)
        };
        let mut mate_flags = 0;
        let (mate_start, mate_reference) = if paired {
            if Flag::MATE_UNMAPPED.isSet(flags) {
                mate_flags |= Self::MF_MATE_UNMAPPED;
            }
            if Flag::MATE_REVERSE_STRAND.isSet(flags) {
                mate_flags |= Self::MF_MATE_NEG_STRAND;
            }
            (
                record.getMateAlignmentStart(),
                record.getMateReferenceIndex()?,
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
        if version.compatibleWith(&CramVersions::CRAM_v3) {
            if original.is_none() {
                return Err("Cannot invoke \"Object.equals(Object)\" because the return value of \"htsjdk.samtools.SAMRecord.getReadBases()\" is null".into());
            }
            if missing_sequence {
                cram_flags |= Self::CF_UNKNOWN_BASES;
            }
        }

        record.tryGetBaseQualities()?;
        let mut qualities = record.qualityBuffer().ok_or(
            "Cannot invoke \"Object.equals(Object)\" because \"this.qualityScores\" is null",
        )?;
        if !record.isNullQualitiesSentinel() {
            cram_flags |= Self::CF_QS_PRESERVED_AS_ARRAY;
        } else if !features.getReadFeaturesList().is_empty() {
            qualities = RecordBytes::from_array(vec![
                Self::MISSING_QUALITY_SCORE as u8;
                read_length as usize
            ]);
            cram_flags |= Self::CF_QS_PRESERVED_AS_ARRAY;
        }
        let group = if let Some(rg) = record.getReadGroup()? {
            *rg.getId().and_then(|id|group_ids.get(id)).ok_or("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"java.util.Map.get(Object)\" is null")?
        } else {
            Self::NO_READGROUP_ID
        };
        let mut strip_nm = !unmapped && !strategy.getStoreNM();
        let mut strip_md = !unmapped && !strategy.getStoreMD();
        if strip_nm || strip_md {
            if let (Some(r), Some(read)) = (reference, original) {
                let cigar = record.getCigar()?;
                if !cigar.isEmpty() && !read.is_empty() {
                    let (md, nm) = calculate_md_nm(cigar, read, r, comparison_start)?;
                    if strip_nm {
                        if let Some(v) = record.getAttribute(SAMTag::NM)? {
                            strip_nm = number(v)? == nm;
                        }
                    }
                    if strip_md {
                        if let Some(text) = record.cram_scalars().and_then(|(index, bytes)| {
                            index.string(bytes, SAMTag::MD.getBinaryTag())
                        }) {
                            strip_md = text.is_none_or(|value| value == md);
                        } else if let Some(v) = record.getAttribute(SAMTag::MD)? {
                            strip_md = matches!(v,Value::String(s) if *s==md);
                        }
                    }
                }
            }
        }
        // See EQH-CRAM-STAGING
        let skip =
            |key: &str| key == "RG" || (strip_nm && key == "NM") || (strip_md && key == "MD");
        let scalars = record
            .cram_scalars()
            .and_then(|(index, bytes)| index.ordered_scalars(bytes));
        let tags = if let Some(fields) = scalars {
            let count = fields.len();
            let mut out = Vec::with_capacity(count);
            for (tag, value) in fields {
                let key = SAMTag::makeStringTag(tag).map_err(SAMAttributeError::Index)?;
                if !skip(key) {
                    out.push(ReadTag::from_attribute(key, value()).map_err(message)?);
                }
            }
            (count != 0).then_some(out)
        } else if let Some(head) = record.tryGetBinaryAttributes()? {
            // Resolve every name before deriving any type, as getAttributes
            // does. The immutable list can be walked again without staging
            // a second vector of key/value pairs.
            let mut count = 0;
            for attr in head.iter() {
                SAMTag::makeStringTag(attr.tag()).map_err(SAMAttributeError::Index)?;
                count += 1;
            }
            let mut out = Vec::with_capacity(count);
            for attr in head.iter() {
                let key = SAMTag::makeStringTag(attr.tag()).map_err(SAMAttributeError::Index)?;
                if skip(key) {
                    continue;
                }
                out.push(ReadTag::from_attribute(key, attr.value().clone()).map_err(message)?);
            }
            Some(out)
        } else {
            None
        };
        Ok(Self {
            reference_index,
            alignment_start,
            alignment_end,
            read_length,
            features,
            mapping_quality: record.getMappingQuality(),
            group,
            tags,
            index,
            bam_flags,
            cram_flags,
            template_size: record.getInferredInsertSize(),
            name,
            bases: if missing_sequence {
                RecordBytes::new(bases)
            } else {
                RecordBytes::from_array(bases)
            },
            qualities,
            cached_cigar: None,
            tag_ids: TagIds::default(),
            mate_flags,
            mate_start,
            mate_reference,
            distance: -1,
            next: None,
            previous: None,
            normalized: false,
        })
    }
    // Equivalence: EQH-CRAM-POOL
    /// Whether every later step of the writer accepts this record: its tags have an encoding, and
    /// the name and the qualities are of a kind that no compressor refuses. False says nothing.
    pub(crate) fn encodable(&self) -> bool {
        let name = self.name.as_deref().unwrap_or_default().as_bytes();
        let qualities = self.getQualityScores();
        (1..=254).contains(&name.len())
            && name.iter().all(|b| (b'!'..=b'~').contains(b))
            && (!self.isForcePreserveQualityScores()
                || qualities.len() == self.read_length as usize)
            && (qualities.iter().all(|&q| q <= 93)
                || qualities
                    .iter()
                    .all(|&q| q == Self::MISSING_QUALITY_SCORE as u8))
            && self.tags.iter().flatten().all(ReadTag::encodable)
            && self.getReadFeatures().iter().all(|feature| match feature {
                Feature::Insertion(f) => f.getSequence().is_some(),
                Feature::SoftClip(f) => f.getSequence().is_some(),
                Feature::Bases(_) | Feature::Scores(_) => false,
                _ => true,
            })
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
    ) -> io::Result<SAMRecord> {
        self.clone().into_sam_record(header)
    }
    // Equivalence: EQH-CRAM-RECORDS
    /// `toSAMRecord`, which moves the arrays, the CIGAR and the values of the tags.
    pub(crate) fn into_sam_record(
        self,
        header: impl Into<Option<Arc<SAMFileHeader>>>,
    ) -> io::Result<SAMRecord> {
        let header = header
            .into()
            .ok_or_else(|| argument("a valid sam header is required cannot be null."))?;
        if !self.normalized {
            return Err(argument(
                "record must be normalized to convert to SAMRecord",
            ));
        }
        let mut record = SAMRecord::new(header.clone());
        let paired = self.isReadPaired();
        let unmapped = self.isSegmentUnmapped();
        record.setReadName(self.name.as_deref());
        let flags = self.sam_flags();
        record
            .setReferenceIndex(self.reference_index)
            .map_err(invalid)?;
        if self.reference_index == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            record.setAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
            record.setMappingQuality(SAMRecord::NO_MAPPING_QUALITY);
        } else {
            record.setAlignmentStart(self.alignment_start);
            record.setMappingQuality(self.mapping_quality);
        }
        if unmapped {
            record.setCigarString(SAMRecord::NO_ALIGNMENT_CIGAR);
        } else {
            let cigar = match self.cached_cigar {
                Some(cigar) => cigar,
                None => self.features.getCigarForReadFeatures(self.read_length)?,
            };
            record.setCigar(cigar);
        }
        if paired {
            record
                .setMateReferenceIndex(self.mate_reference)
                .map_err(invalid)?;
            record.setMateAlignmentStart(self.mate_start.max(SAMRecord::NO_ALIGNMENT_START));
        } else {
            record
                .setMateReferenceIndex(SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX)
                .map_err(invalid)?;
            record.setMateAlignmentStart(SAMRecord::NO_ALIGNMENT_START);
        }
        record.setFlags(flags);
        record.setInferredInsertSize(self.template_size);
        record.setSharedBuffers(self.bases, self.qualities);
        for tag in self.tags.into_iter().flatten() {
            let (key, value) = tag.into_key_and_value();
            record.setAttribute(&*key, value).map_err(invalid)?;
        }
        if self.group != Self::NO_READGROUP_ID {
            let groups = header.getReadGroups();
            let rg = groups.get(self.group as usize).ok_or_else(|| {
                let (group, length) = (self.group, groups.len());
                let text = format!("Index {group} out of bounds for length {length}");
                thrown::list_index(ErrorKind::InvalidData, text)
            })?;
            record
                .setAttribute(SAMTag::RG, rg.getId().map(Value::from))
                .map_err(invalid)?;
        }
        Ok(record)
    }
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn sam_flags(&self) -> i32 {
        let mut flags = self.bam_flags & (COPIED_BITS | PAIRED_BITS);
        if self.isReadPaired() {
            if self.mate_flags & Self::MF_MATE_NEG_STRAND != 0 {
                flags |= Flag::MATE_REVERSE_STRAND.intValue();
            }
            if self.mate_flags & Self::MF_MATE_UNMAPPED != 0 {
                flags |= Flag::MATE_UNMAPPED.intValue();
            }
        }
        flags
    }
    /// Assign the default name on a standalone record. For linked segments,
    /// use assignReadNameInSlice to propagate it to both immediate neighbors.
    pub fn assignReadName(&mut self) {
        if self.name.is_none() {
            self.name = Some(self.index.to_string());
        }
    }
    pub fn assignReadNameInSlice(records: &mut [Self], index: usize) -> io::Result<()> {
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

    // Equivalence: EQH-CRAM-RECORDS
    pub fn resolveQualityScores(&mut self) -> io::Result<()> {
        if self.isForcePreserveQualityScores() {
            let scores = self.getQualityScores();
            if !scores.is_empty() && !scores.contains(&(Self::MISSING_QUALITY_SCORE as u8)) {
                return Ok(());
            }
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
            let n = usize::try_from(self.read_length).map_err(|_| {
                thrown::negative_size(ErrorKind::InvalidData, self.read_length.to_string())
            })?;
            let mut scores = vec![Self::DEFAULT_QUALITY_SCORE; n];
            let mut missing = true;
            for f in self.getReadFeatures() {
                let p = f.getPosition().wrapping_sub(1);
                let q = match f {
                    Feature::BaseQualityScore(v) => v.getQualityScore(),
                    Feature::ReadBase(v) => v.getQualityScore(),
                    Feature::Scores(v) => {
                        let src=v.getScores().ok_or_else(|| thrown::null_pointer(ErrorKind::InvalidData, "Cannot read the array length because the return value of \"htsjdk.samtools.cram.encoding.readfeatures.Scores.getScores()\" is null"))?;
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
    ) -> io::Result<()> {
        let bases = if self.isUnknownBases() || self.read_length == 0 {
            Vec::new()
        } else {
            Features::restoreReadBases(Some(self.getReadFeatures()),false,self.alignment_start,self.read_length,
                region.ok_or_else(|| thrown::null_pointer(ErrorKind::InvalidData, "Cannot invoke \"htsjdk.samtools.cram.build.CRAMReferenceRegion.getRegionStart()\" because \"cramReferenceRegion\" is null"))?,matrix)?
        };
        self.bases = RecordBytes::new(bases);
        Ok(())
    }
    pub fn restoreBasesAndTags(
        &mut self,
        region: &CRAMReferenceRegion<'_>,
        matrix: &SubstitutionMatrix,
    ) -> io::Result<()> {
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
                    tags.push(ReadTag::from_attribute("MD", md.into()).map_err(invalid)?);
                }
            }
            if need_nm && decoded.nmCount >= 0 {
                let nm = ReadTag::from_attribute("NM", decoded.nmCount.into());
                tags.push(nm.map_err(invalid)?);
            }
        }
        Ok(())
    }

    /// Walk the forward links. Java objects are represented by slice slots,
    /// independent of sequential index and records-to-next-fragment distance.
    pub fn restoreMateInfo(records: &mut [Self], first: usize) -> io::Result<()> {
        if segment(records, first)?.next.is_none() {
            return Ok(());
        }
        let mut current = first;
        let mut count = 0usize;
        while let Some(next) = records[current].next {
            if count == records.len() {
                return Err(io::Error::other("Cycle in CRAM segment links"));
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
    fn set_next_mate(records: &mut [Self], index: usize, next: usize) -> io::Result<()> {
        let mate = segment(records, next)?;
        let reference = mate.reference_index;
        let start = if reference == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            SAMRecord::NO_ALIGNMENT_START
        } else {
            mate.alignment_start
        };
        let unmapped = mate.isSegmentUnmapped();
        let reverse = Flag::READ_REVERSE_STRAND.isSet(mate.bam_flags);
        let current = &mut records[index];
        current.mate_reference = reference;
        current.mate_start = start;
        flag(&mut current.mate_flags, Self::MF_MATE_UNMAPPED, unmapped);
        flag(&mut current.mate_flags, Self::MF_MATE_NEG_STRAND, reverse);
        flag(
            &mut current.bam_flags,
            Flag::MATE_UNMAPPED.intValue(),
            unmapped,
        );
        flag(
            &mut current.bam_flags,
            Flag::MATE_REVERSE_STRAND.intValue(),
            reverse,
        );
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
        self.isPlacedWithWarning(|message| {
            Log::getInstance("CRAMCompressionRecord").warn([message])
        })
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
        self.tag_ids = TagIds(OnceLock::from(value.into()));
    }
    pub fn getTagIdsIndex(&self) -> Option<&Arc<Mutex<MutableInt>>> {
        self.tag_ids.get()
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
    fn tag_index(&self) -> Option<i32> {
        self.tag_ids
            .get()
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
            let first = segment(left, a).map_err(message)?;
            let second = segment(right, b).map_err(message)?;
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
            tags.iter().fold(1i32, |h, t| hash_step(h, t.hashCode()))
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
        .fold(self.alignment_start, hash_step)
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
            let rec = segment(records, i).map_err(message)?;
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
fn argument(message: impl Into<String>) -> io::Error {
    thrown::argument(ErrorKind::InvalidData, message)
}
fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn segment(records: &[CRAMCompressionRecord], index: usize) -> io::Result<&CRAMCompressionRecord> {
    records
        .get(index)
        .ok_or_else(|| bounds(index as i32, records.len()))
}
fn byte_hash(bytes: &[u8]) -> i32 {
    bytes
        .iter()
        .fold(1, |h, &b| hash_step(h, i32::from(b as i8)))
}
fn number(v: &Value) -> io::Result<i32> {
    match v {
        Value::Float(n)=>Ok(*n as i32),
        _=>v.asInteger().map(|n|n as i32).ok_or_else(||{
            let name=v.className();
            thrown::cast(ErrorKind::InvalidData, format!("class {name} cannot be cast to class java.lang.Number ({name} and java.lang.Number are in module java.base of loader 'bootstrap')"))
        }),
    }
}

// The SAM-side calculation checks stored MD/NM before they can be dropped.
// In particular, a deletion cut short by the end of the reference contributes
// a partial MD token but no edit count. Fused read restoration is different.
// Equivalence: EQH-CRAM-MATCHES
fn calculate_md_nm(
    cigar: &Cigar,
    read: &[u8],
    reference: &[u8],
    start: i32,
) -> io::Result<(String, i32)> {
    let mut rp = start.wrapping_sub(1);
    let mut pos = 0i32;
    let mut count = 0i32;
    let mut edits = 0i32;
    let mut md = String::new();
    'blocks: for elem in cigar.getCigarElements() {
        let n = elem.getLength();
        match elem.getOperator() {
            Op::M | Op::EQ | Op::X => {
                // from_window has already validated every original byte
                // against the 127-entry normalization table.
                if exact_run(read, pos, reference, rp, n) {
                    count = count.wrapping_add(n);
                    pos = pos.wrapping_add(n);
                    rp = rp.wrapping_add(n);
                    continue;
                }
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
                    if b == raw || b == 0 || bases_equal(b, raw) {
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
                        let text = format!(
                            "Not a valid Unicode code point: 0x{:X}",
                            i32::from(raw as i8)
                        );
                        return Err(argument(text));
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
