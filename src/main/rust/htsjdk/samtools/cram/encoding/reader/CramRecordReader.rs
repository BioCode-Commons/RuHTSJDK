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

//! Decode the data series for a slice into unnormalized CRAM records.
//! The caller owns the decompressed streams. Every series bound to a given
//! content ID advances the same cursor, even for nested array encodings.
#![allow(non_snake_case)]

use super::DataSeriesReader;
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{
    cram::{
        encoding::{readfeatures::*, FactoryValue},
        r#ref::ReferenceContext,
        structure::{
            CRAMCompressionRecord as Record, CRAMReadFeature as Feature, CompressionHeader,
            DataSeries::{self, *},
            DataSeriesType, ReadTag, SliceBlocksReadStreams, TagKeyInfo,
        },
    },
    util::decode_utf8,
    SAMFlag, SAMRecord, ValidationStringency,
};
use std::io::{self, ErrorKind};

// Initialization order matters when more than one descriptor is malformed.
// The field names also identify a missing reader when first used.
const SERIES: &[(DataSeries, &str)] = &[
    (BF_BitFlags, "bitFlagsCodec"),
    (CF_CompressionBitFlags, "compressionBitFlagsCodec"),
    (RL_ReadLength, "readLengthCodec"),
    (AP_AlignmentPositionOffset, "alignmentStartCodec"),
    (RG_ReadGroup, "readGroupCodec"),
    (RN_ReadName, "readNameCodec"),
    (NF_RecordsToNextFragment, "distanceToNextFragmentCodec"),
    (FN_NumberOfReadFeatures, "numberOfReadFeaturesCodec"),
    (FP_FeaturePosition, "readFeaturePositionCodec"),
    (FC_FeatureCode, "readFeatureCodeCodec"),
    (BA_Base, "baseCodec"),
    (BS_BaseSubstitutionCode, "baseSubstitutionCodec"),
    (IN_Insertion, "insertionCodec"),
    (SC_SoftClip, "softClipCodec"),
    (HC_HardClip, "hardClipCodec"),
    (PD_padding, "paddingCodec"),
    (DL_DeletionLength, "deletionLengthCodec"),
    (MQ_MappingQualityScore, "mappingScoreCodec"),
    (MF_MateBitFlags, "mateBitFlagCodec"),
    (NS_NextFragmentReferenceSequenceID, "mateReferenceIdCodec"),
    (NP_NextFragmentAlignmentStart, "mateAlignmentStartCodec"),
    (TS_InsertSize, "insertSizeCodec"),
    (TL_TagIdList, "tagIdListCodec"),
    (RI_RefId, "refIdCodec"),
    (RS_RefSkip, "refSkipCodec"),
    (BB_Bases, "basesCodec"),
    (QS_QualityScore, "qualityScoreCodec"),
    (QQ_scores, "qualityScoresCodec"),
];

// Equivalence: EQH-CRAM-AHEAD
// Resolve once per dictionary entry. A missing codec is still an error
// only if the reader reaches this field.
struct BoundTag {
    key: TagKeyInfo,
    slot: Option<usize>,
}

pub struct CramRecordReader<'a> {
    reference: ReferenceContext,
    delta: bool,
    preserve_names: bool,
    stringency: ValidationStringency,
    fixed: [Option<DataSeriesReader<'a>>; DataSeries::values().len()],
    scores: DataSeriesReader<'a>,
    tags: Vec<DataSeriesReader<'a>>,
    keys: Vec<Vec<Option<BoundTag>>>,
    // See EQH-CRAM-SERIES
    /// Storage for the bytes of a tag.
    buffer: Vec<u8>,
}
impl<'a> CramRecordReader<'a> {
    /// Pass the slice's compression header, reference context and read
    /// streams. Construct the latter from its blocks and compressor cache.
    pub fn new(
        header: &CompressionHeader,
        reference: ReferenceContext,
        streams: &'a mut SliceBlocksReadStreams,
        stringency: ValidationStringency,
    ) -> io::Result<Self> {
        let inputs = streams.factoryReadStreams();
        let map = header.getEncodingMap();
        let mut fixed = std::array::from_fn(|_| None);
        for &(series, _) in SERIES {
            if let Some(d) = map.getEncodingDescriptorForDataSeries(series) {
                fixed[series as usize] =
                    Some(DataSeriesReader::new(series.getType(), &d, inputs.clone())?);
            }
        }
        // QS has both a scalar and a bulk interpretation, sharing one stream.
        let scores = DataSeriesReader::new(
            DataSeriesType::BYTE_ARRAY,
            &*map.getEncodingDescriptorForDataSeries(QS_QualityScore)
                .ok_or_else(||thrown::null_pointer(ErrorKind::InvalidData, "Cannot invoke \"htsjdk.samtools.cram.structure.EncodingDescriptor.getEncodingID()\" because \"encodingDescriptor\" is null"))?,
            inputs.clone(),
        )?;
        let mut tags = Vec::new();
        let mut ids = Vec::new();
        for (&id, descriptor) in header.getTagEncodingMap() {
            ids.push(id);
            tags.push(DataSeriesReader::new(
                DataSeriesType::BYTE_ARRAY,
                descriptor,
                inputs.clone(),
            )?);
        }
        let dictionary = header.getTagIDDictionary().ok_or_else(|| {
            thrown::null_pointer(
                ErrorKind::InvalidData,
                "Cannot read the array length because \"dictionary\" is null",
            )
        })?;
        let mut keys = Vec::with_capacity(dictionary.len());
        for row in dictionary {
            let mut resolved = Vec::with_capacity(row.len());
            for id in row {
                let key = ReadTag::name3BytesToInt(id).map_err(invalid)?;
                resolved.push(
                    header
                        .getTagKeyCache()
                        .and_then(|cache| cache.get(key))
                        .cloned()
                        .map(|key| BoundTag {
                            slot: ids.binary_search(&key.keyType3BytesAsInt).ok(),
                            key,
                        }),
                );
            }
            keys.push(resolved);
        }
        Ok(Self {
            reference,
            delta: header.isAPDelta(),
            preserve_names: header.isPreserveReadNames(),
            stringency,
            fixed,
            scores,
            tags,
            keys,
            buffer: Vec::new(),
        })
    }

    /// The caller supplies the previous alignment start, or the initial
    /// slice alignment start for the first record. Negative deltas are legal.
    pub fn readCRAMRecord(
        &mut self,
        sequential_index: i64,
        previous_start: i32,
    ) -> io::Result<Record> {
        self.read_record::<false>(sequential_index, previous_start, &mut Vec::new())
    }

    // Equivalence: EQH-CRAM-AHEAD
    /// The packed caller admits only warning-free placements and checked
    /// tag dictionaries. A refusal abandons the whole prediction before any lookup.
    pub(crate) fn read_record<const PACK: bool>(
        &mut self,
        sequential_index: i64,
        previous_start: i32,
        fields: &mut Vec<u8>,
    ) -> io::Result<Record> {
        let mut bam_flags = self.integer(BF_BitFlags)?;
        let cram_flags = self.integer(CF_CompressionBitFlags)?;
        let reference = if self.reference.isMultiRef() {
            self.integer(RI_RefId)?
        } else {
            self.reference.getReferenceContextID()
        };
        let length = self.integer(RL_ReadLength)?;
        let value = self.integer(AP_AlignmentPositionOffset)?;
        let start = if self.delta {
            previous_start.wrapping_add(value)
        } else {
            value
        };
        if PACK {
            // Record::new calls isPlaced, which logs on inconsistent placement.
            // Refuse these before constructing the record, even on the reader.
            let unmapped = Record::isSegmentUnmappedFlags(bam_flags);
            if !(1..=1_048_576).contains(&length)
                || !((start > 0 && reference >= 0) || (unmapped && start == 0 && reference >= -1))
            {
                return Err(ErrorKind::Unsupported.into());
            }
        }
        let group = self.integer(RG_ReadGroup)?;
        let mut name = if self.preserve_names {
            let bytes = self.bytes(RN_ReadName)?;
            if PACK && bytes.len() > 4096 {
                return Err(ErrorKind::Unsupported.into());
            }
            Some(decode_utf8(bytes))
        } else {
            None
        };
        let mut mate_flags = 0;
        let mut mate_reference = SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX;
        let mut mate_start = 0;
        let mut template_size = 0;
        let mut distance = -1;
        if Record::isDetachedFlags(cram_flags) {
            mate_flags = self.integer(MF_MateBitFlags)?;
            if mate_flags & Record::MF_MATE_NEG_STRAND != 0 {
                bam_flags |= SAMFlag::MATE_REVERSE_STRAND.intValue();
            }
            if mate_flags & Record::MF_MATE_UNMAPPED != 0 {
                bam_flags |= SAMFlag::MATE_UNMAPPED.intValue();
            }
            if !self.preserve_names {
                name = Some(decode_utf8(self.bytes(RN_ReadName)?));
            }
            mate_reference = self.integer(NS_NextFragmentReferenceSequenceID)?;
            mate_start = self.integer(NP_NextFragmentAlignmentStart)?;
            template_size = self.integer(TS_InsertSize)?;
        } else if Record::isHasMateDownStreamFlags(cram_flags) {
            distance = self.integer(NF_RecordsToNextFragment)?;
        }

        let list = self.integer(TL_TagIdList)?;
        let keys = self.keys.get(list as usize).ok_or_else(|| {
            thrown::array_index(
                ErrorKind::InvalidData,
                format!("Index {list} out of bounds for length {}", self.keys.len()),
            )
        })?;
        // A mapped record may gain MD and NM in restoreBasesAndTags. Leave
        // room without allocating a temporary list for tagless reads.
        let unmapped = Record::isSegmentUnmappedFlags(bam_flags);
        let mut tags = if PACK {
            Vec::new()
        } else {
            let extra = if keys.is_empty() || unmapped { 0 } else { 2 };
            Vec::with_capacity(keys.len() + extra)
        };
        for key in keys {
            let key = key.as_ref().ok_or_else(|| {
                thrown::null_pointer(
                    ErrorKind::InvalidData,
                    "Cannot read field \"keyType3BytesAsInt\" because \"cached\" is null",
                )
            })?;
            let slot=key.slot.ok_or_else(||thrown::null_pointer(ErrorKind::InvalidData, "Cannot invoke \"htsjdk.samtools.cram.encoding.reader.DataSeriesReader.readData()\" because \"dataSeriesReader\" is null"))?;
            let reader = &mut self.tags[slot];
            let key = &key.key;
            let data = as_bytes(reader.readDataReusing(std::mem::take(&mut self.buffer))?)?;
            if PACK {
                pack_tag(fields, key, &data)?;
            } else {
                tags.push(
                    ReadTag::fromCached(key, &data, self.stringency)
                        .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?,
                );
            }
            self.buffer = data;
        }

        let mut mapping_quality = 0;
        let mut features = Vec::new();
        let mut bases = Vec::new();
        let mut qualities = Vec::new();
        let unknown = Record::isUnknownBasesFlags(cram_flags);
        if !unmapped {
            let count = self.integer(FN_NumberOfReadFeatures)?;
            if PACK && count > 256 {
                return Err(ErrorKind::Unsupported.into());
            }
            if count > 0 {
                features.reserve_exact(count.min(16) as usize);
            }
            let mut pos = 0i32;
            for _ in 0..count {
                let op = self.byte(FC_FeatureCode)?;
                pos = pos.wrapping_add(self.integer(FP_FeaturePosition)?);
                features.push(self.feature(pos, op)?);
            }
            mapping_quality = self.integer(MQ_MappingQualityScore)?;
        } else if !unknown {
            let size = usize::try_from(length)
                .map_err(|_| thrown::negative_size(ErrorKind::InvalidData, length.to_string()))?;
            bases
                .try_reserve_exact(size)
                .map_err(|e| io::Error::new(ErrorKind::OutOfMemory, e))?;
            for _ in 0..size {
                bases.push(self.byte(BA_Base)? as u8);
            }
        }
        // An unmapped record with unknown bases consumes no QS bytes, even
        // when its compression flags also request array preservation.
        if (!unmapped || !unknown) && Record::isForcePreserveQualityScoresFlags(cram_flags) {
            qualities = as_bytes(self.scores.readDataArray(length)?)?;
        }

        Record::new(
            sequential_index,
            bam_flags,
            cram_flags,
            name,
            length,
            reference,
            start,
            template_size,
            mapping_quality,
            Some(qualities),
            Some(bases),
            (!tags.is_empty()).then_some(tags),
            (!features.is_empty()).then_some(features),
            group,
            mate_flags,
            mate_reference,
            mate_start,
            distance,
        )
        .map_err(invalid)
    }

    fn feature(&mut self, pos: i32, op: i8) -> io::Result<Feature> {
        Ok(match op {
            ReadBase::operator => {
                ReadBase::new(pos, self.byte(BA_Base)?, self.byte(QS_QualityScore)?).into()
            }
            Substitution::operator => {
                Substitution::new(pos, self.byte(BS_BaseSubstitutionCode)?).into()
            }
            Insertion::operator => Insertion::new(pos, self.bytes(IN_Insertion)?).into(),
            SoftClip::operator => SoftClip::new(pos, self.bytes(SC_SoftClip)?).into(),
            HardClip::operator => HardClip::new(pos, self.integer(HC_HardClip)?).into(),
            Padding::operator => Padding::new(pos, self.integer(PD_padding)?).into(),
            Deletion::operator => Deletion::new(pos, self.integer(DL_DeletionLength)?).into(),
            RefSkip::operator => RefSkip::new(pos, self.integer(RS_RefSkip)?).into(),
            InsertBase::operator => InsertBase::new(pos, self.byte(BA_Base)?).into(),
            BaseQualityScore::operator => {
                BaseQualityScore::new(pos, self.byte(QS_QualityScore)?).into()
            }
            Bases::operator => Bases::new(pos, self.bytes(BB_Bases)?).into(),
            Scores::operator => Scores::new(pos, self.bytes(QQ_scores)?).into(),
            _ => {
                return Err(thrown::runtime(
                    ErrorKind::InvalidData,
                    format!("Unknown read feature operator: {op}"),
                ))
            }
        })
    }
    fn data(&mut self, series: DataSeries) -> io::Result<FactoryValue> {
        let reader=self.fixed[series as usize].as_mut().ok_or_else(||{
            let field=SERIES.iter().find(|(key,_)|*key==series).map_or(series.name(),|&(_,field)|field);
            thrown::null_pointer(ErrorKind::InvalidData, format!("Cannot invoke \"htsjdk.samtools.cram.encoding.reader.DataSeriesReader.readData()\" because \"this.{field}\" is null"))
        })?;
        reader.readData()
    }
    fn integer(&mut self, series: DataSeries) -> io::Result<i32> {
        match self.data(series)? {
            FactoryValue::Integer(n) => Ok(n),
            v => Err(cast_error(v, "java.lang.Integer")),
        }
    }
    fn byte(&mut self, series: DataSeries) -> io::Result<i8> {
        match self.data(series)? {
            FactoryValue::Byte(n) => Ok(n),
            v => Err(cast_error(v, "java.lang.Byte")),
        }
    }
    fn bytes(&mut self, series: DataSeries) -> io::Result<Vec<u8>> {
        as_bytes(self.data(series)?)
    }
}

// Equivalence: EQH-CRAM-AHEAD
/// Exactly the payloads for which ReadTag::readSingleValue and
/// BinaryTagCodec agree. Require complete fields, even for a string.
fn pack_tag(out: &mut Vec<u8>, key: &TagKeyInfo, data: &[u8]) -> io::Result<()> {
    if out.len() + 3 + data.len() > out.capacity() {
        return Err(ErrorKind::Unsupported.into());
    }
    let kind = key.r#type as u8;
    let valid = match kind {
        b'A' => data.len() == 1 && data.is_ascii(),
        b'c' | b'C' => data.len() == 1,
        b's' | b'S' => data.len() == 2,
        b'i' | b'I' | b'f' => data.len() == 4,
        b'B' | b'H' => {
            // The packed stream has no field lengths. Require the ordinary
            // decoder to consume this entire array or hexadecimal string.
            let mut input = data;
            ReadTag::readSingleValue(kind, &mut input, ValidationStringency::SILENT).is_ok()
                && input.is_empty()
        }
        b'Z' => data
            .strip_suffix(&[0])
            .is_some_and(|v| v.is_ascii() && !v.contains(&0)),
        _ => false,
    };
    if !valid {
        return Err(ErrorKind::Unsupported.into());
    }
    out.extend_from_slice(&key.code.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(data);
    Ok(())
}

fn as_bytes(value: FactoryValue) -> io::Result<Vec<u8>> {
    match value {
        FactoryValue::ByteArray(data) => Ok(data),
        v => Err(cast_error(v, "[B")),
    }
}
fn cast_error(value: FactoryValue, target: &str) -> io::Error {
    let source = match value {
        FactoryValue::Byte(_) => "java.lang.Byte",
        FactoryValue::Integer(_) => "java.lang.Integer",
        FactoryValue::Long(_) => "java.lang.Long",
        FactoryValue::ByteArray(_) => "[B",
    };
    thrown::cast(ErrorKind::InvalidData, format!("class {source} cannot be cast to class {target} ({source} and {target} are in module java.base of loader 'bootstrap')"))
}
fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
