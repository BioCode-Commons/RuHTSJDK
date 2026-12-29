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

//! Serialize CRAM records in the order prescribed for interleaved data
//! series. The writer owns the slice buffers and retains their positions
//! across calls, including a partial write if a later field fails.
#![allow(non_snake_case)]

use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::cram::{
    encoding::{
        core::experimental::ExperimentalEncoding,
        encoding_factory::{FixedTag, SeriesWriter},
        CRAMEncoding, EncodingFactory, FactoryCodec, FactoryEncoding,
        FactoryValue::{self, Byte, ByteArray, Integer},
        FactoryWriteStreams,
    },
    r#ref::ReferenceContext,
    structure::{
        block::Block,
        CRAMCodecModelContext, CRAMCompressionRecord as Record, CRAMReadFeature as Feature,
        CompressionHeader,
        DataSeries::{self, *},
        DataSeriesType, EncodingDescriptor, RawStreams, SliceBlocks, SliceBlocksWriteStreams,
    },
};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
};

// Constructor order determines which missing or invalid descriptor fails first.
// The writer has no encoding for the read-only BB and QQ feature types.
const SERIES: &[DataSeries] = &[
    BF_BitFlags,
    CF_CompressionBitFlags,
    RL_ReadLength,
    AP_AlignmentPositionOffset,
    RG_ReadGroup,
    RN_ReadName,
    NF_RecordsToNextFragment,
    FN_NumberOfReadFeatures,
    FP_FeaturePosition,
    FC_FeatureCode,
    BA_Base,
    QS_QualityScore,
    BS_BaseSubstitutionCode,
    IN_Insertion,
    SC_SoftClip,
    HC_HardClip,
    PD_padding,
    DL_DeletionLength,
    MQ_MappingQualityScore,
    MF_MateBitFlags,
    NS_NextFragmentReferenceSequenceID,
    NP_NextFragmentAlignmentStart,
    TS_InsertSize,
    TL_TagIdList,
    RI_RefId,
    RS_RefSkip,
];

pub struct CramRecordWriter<'a> {
    header: &'a CompressionHeader,
    reference: ReferenceContext,
    streams: SliceBlocksWriteStreams<'a>,
    fixed: Vec<(DataSeries, FactoryEncoding)>,
    scores: FactoryEncoding,
    tags: BTreeMap<i32, FactoryEncoding>,
}

impl<'a> CramRecordWriter<'a> {
    /// Supply the slice's compression header and its alignment context's
    /// reference context. Resolve all encodings before accepting records.
    pub fn new(header: &'a CompressionHeader, reference: ReferenceContext) -> io::Result<Self> {
        let mut streams = SliceBlocksWriteStreams::new(header);
        let outputs = streams.factoryWriteStreams();
        let prepare = |ty, descriptor: &EncodingDescriptor| -> io::Result<FactoryEncoding> {
            let encoding = EncodingFactory::createCRAMEncoding(ty, descriptor)?;
            encoding.buildWriteCodec(outputs.clone())?;
            Ok(encoding)
        };
        let map = header.getEncodingMap();
        let mut fixed = Vec::with_capacity(SERIES.len());
        for &series in SERIES {
            let descriptor=map.getEncodingDescriptorForDataSeries(series).ok_or_else(||thrown::argument(ErrorKind::InvalidInput, format!("Attempt to create data series writer for data series {series} for which no encoding can be found")))?;
            fixed.push((series, prepare(series.getType(), &descriptor)?));
        }
        let scores = prepare(
            DataSeriesType::BYTE_ARRAY,
            &map.getEncodingDescriptorForDataSeries(QS_QualityScore)
                .expect("QS was resolved above"),
        )?;
        let mut tags = BTreeMap::new();
        for (&id, descriptor) in header.getTagEncodingMap() {
            tags.insert(id, prepare(DataSeriesType::BYTE_ARRAY, descriptor)?);
        }
        drop(outputs);
        Ok(Self {
            header,
            reference,
            streams,
            fixed,
            scores,
            tags,
        })
    }

    pub fn writeToSliceBlocks(
        &mut self,
        context: Option<&CRAMCodecModelContext>,
        records: &[Record],
        initial_start: i32,
    ) -> io::Result<SliceBlocks> {
        self.write_records(records, initial_start)?;
        self.streams.flushStreamsToBlocks(context)
    }

    /// The streams of the slice before their compression.
    pub(crate) fn into_streams(
        mut self,
        records: &[Record],
        initial_start: i32,
    ) -> io::Result<(Block, RawStreams)> {
        self.write_records(records, initial_start)?;
        self.streams.into_streams()
    }

    fn write_records(&mut self, records: &[Record], initial_start: i32) -> io::Result<()> {
        // Keep encodings fixed for the lifetime of this writer, and reborrow
        // their shared cursors for a batch. The constructor already validated
        // these codecs and issued any experimental codec warnings.
        let streams = self.streams.factoryWriteStreams();
        let mut writers = ExperimentalEncoding::withWarningHandler(
            |_, _| {},
            || Writers::bind(streams, &self.fixed, &self.scores, &self.tags),
        )?;
        let mut previous = initial_start;
        for record in records {
            writers.record(self.header, self.reference, record, previous)?;
            previous = record.getAlignmentStart();
        }
        Ok(())
    }
}

// Equivalence: EQH-CRAM-INT-TAGS
struct TagWriter<'a> {
    codec: FactoryCodec<'a>,
    fixed: Option<FixedTag<'a>>,
}

// Equivalence: EQH-CRAM-OUTPUT, EQH-CRAM-INT-TAGS
struct Writers<'a> {
    fixed: [Option<SeriesWriter<'a>>; DataSeries::values().len()],
    scores: SeriesWriter<'a>,
    tags: BTreeMap<i32, TagWriter<'a>>,
}

impl<'a> Writers<'a> {
    fn bind(
        output: FactoryWriteStreams<'a>,
        encodings: &[(DataSeries, FactoryEncoding)],
        quality: &FactoryEncoding,
        tag_encodings: &BTreeMap<i32, FactoryEncoding>,
    ) -> io::Result<Self> {
        let mut fixed = std::array::from_fn(|_| None);
        for (series, encoding) in encodings {
            fixed[*series as usize] = Some(SeriesWriter::bind(&output, encoding)?);
        }
        let scores = SeriesWriter::bind(&output, quality)?;
        let mut tags = BTreeMap::new();
        for (&id, encoding) in tag_encodings {
            tags.insert(
                id,
                TagWriter {
                    codec: encoding.buildWriteCodec(output.clone())?,
                    fixed: FixedTag::bind(&output, encoding),
                },
            );
        }
        Ok(Self {
            fixed,
            scores,
            tags,
        })
    }

    fn series(&mut self, series: DataSeries) -> &mut SeriesWriter<'a> {
        self.fixed[series as usize]
            .as_mut()
            .expect("all writer series are bound")
    }

    fn write(&mut self, series: DataSeries, value: FactoryValue) -> io::Result<()> {
        self.series(series).write(value)
    }

    fn name(&mut self, r: &Record) -> io::Result<()> {
        let name=r.getReadName().ok_or_else(||thrown::null_pointer(ErrorKind::InvalidData, "Cannot invoke \"String.getBytes(java.nio.charset.Charset)\" because the return value of \"htsjdk.samtools.cram.structure.CRAMCompressionRecord.getReadName()\" is null"))?;
        self.series(RN_ReadName).array(name.as_bytes())
    }

    fn record(
        &mut self,
        header: &CompressionHeader,
        reference: ReferenceContext,
        r: &Record,
        previous: i32,
    ) -> io::Result<()> {
        self.write(BF_BitFlags, Integer(r.getBAMFlags()))?;
        self.write(CF_CompressionBitFlags, Integer(r.getCRAMFlags()))?;
        if reference.isMultiRef() {
            self.write(RI_RefId, Integer(r.getReferenceIndex()))?;
        }
        self.write(RL_ReadLength, Integer(r.getReadLength()))?;
        let start = if header.isAPDelta() {
            r.getAlignmentStart().wrapping_sub(previous)
        } else {
            r.getAlignmentStart()
        };
        self.write(AP_AlignmentPositionOffset, Integer(start))?;
        self.write(RG_ReadGroup, Integer(r.getReadGroupID()))?;
        if header.isPreserveReadNames() {
            self.name(r)?;
        }

        if r.isDetached() {
            self.write(MF_MateBitFlags, Integer(r.getMateFlags()))?;
            if !header.isPreserveReadNames() {
                self.name(r)?;
            }
            self.write(
                NS_NextFragmentReferenceSequenceID,
                Integer(r.getMateReferenceIndex()),
            )?;
            self.write(
                NP_NextFragmentAlignmentStart,
                Integer(r.getMateAlignmentStart()),
            )?;
            self.write(TS_InsertSize, Integer(r.getTemplateSize()))?;
        } else if r.isHasMateDownStream() {
            self.write(
                NF_RecordsToNextFragment,
                Integer(r.getRecordsToNextFragment()),
            )?;
        }

        let id=r.getTagIdsIndex().ok_or_else(||thrown::null_pointer(ErrorKind::InvalidData, "Cannot read field \"value\" because the return value of \"htsjdk.samtools.cram.structure.CRAMCompressionRecord.getTagIdsIndex()\" is null"))?.lock().unwrap_or_else(|e|e.into_inner()).value;
        self.write(TL_TagIdList, Integer(id))?;
        for tag in r.getTags().unwrap_or_default() {
            let mut writer = self.tags.get_mut(&tag.keyType3BytesAsInt);
            if let (
                Some(TagWriter {
                    fixed: Some(fixed), ..
                }),
                crate::htsjdk::samtools::SAMTagValue::Integer(n),
            ) = (writer.as_deref_mut(), tag.getValue())
            {
                if fixed.write_integer(tag.getType(), *n)? {
                    continue;
                }
            }
            // Convert the value before reporting an absent destination.
            let data = tag
                .getValueAsByteArray()
                .map_err(|e| io::Error::new(ErrorKind::InvalidData, e))?;
            let writer=writer.ok_or_else(||thrown::null_pointer(ErrorKind::InvalidData, "Cannot invoke \"htsjdk.samtools.cram.encoding.writer.DataSeriesWriter.writeData(Object)\" because \"writer\" is null"))?;
            writer.codec.write(ByteArray(data))?;
        }

        if !r.isSegmentUnmapped() {
            self.write(
                FN_NumberOfReadFeatures,
                Integer(r.getReadFeatures().len() as i32),
            )?;
            let mut previous = 0;
            for feature in r.getReadFeatures() {
                self.write(FC_FeatureCode, Byte(feature.getOperator()))?;
                self.write(
                    FP_FeaturePosition,
                    Integer(feature.getPosition().wrapping_sub(previous)),
                )?;
                previous = feature.getPosition();
                self.feature(header, feature)?;
            }
            self.write(MQ_MappingQualityScore, Integer(r.getMappingQuality()))?;
        } else if !r.isUnknownBases() {
            self.series(BA_Base).bases(r.getReadBases())?;
        }
        // Unlike the reader, this write also occurs for unmapped records
        // that carry both the unknown-bases and preserve-as-array flags.
        if r.isForcePreserveQualityScores() {
            self.scores.array(r.getQualityScores())?;
        }
        Ok(())
    }

    fn feature(&mut self, header: &CompressionHeader, f: &Feature) -> io::Result<()> {
        match f {
            Feature::ReadBase(v) => {
                self.write(BA_Base, Byte(v.getBase()))?;
                self.write(QS_QualityScore, Byte(v.getQualityScore()))
            }
            Feature::Substitution(v) => {
                let code = if v.getCode() < 0 {
                    header.getSubstitutionMatrix().ok_or_else(||thrown::null_pointer(ErrorKind::InvalidData, "Cannot invoke \"htsjdk.samtools.cram.structure.SubstitutionMatrix.code(byte, byte)\" because the return value of \"htsjdk.samtools.cram.structure.CompressionHeader.getSubstitutionMatrix()\" is null"))?.code(v.getReferenceBase(),v.getBase()).map_err(invalid)?
                } else {
                    v.getCode()
                };
                self.write(BS_BaseSubstitutionCode, Byte(code))
            }
            Feature::Insertion(v) => self.series(IN_Insertion).array(sequence(v.getSequence())?),
            Feature::SoftClip(v) => self.series(SC_SoftClip).array(sequence(v.getSequence())?),
            Feature::HardClip(v) => self.write(HC_HardClip, Integer(v.getLength())),
            Feature::Padding(v) => self.write(PD_padding, Integer(v.getLength())),
            Feature::Deletion(v) => self.write(DL_DeletionLength, Integer(v.getLength())),
            Feature::RefSkip(v) => self.write(RS_RefSkip, Integer(v.getLength())),
            Feature::InsertBase(v) => self.write(BA_Base, Byte(v.getBase())),
            Feature::BaseQualityScore(v) => self.write(QS_QualityScore, Byte(v.getQualityScore())),
            Feature::Bases(_) | Feature::Scores(_) => Err(thrown::runtime(
                ErrorKind::InvalidData,
                format!(
                    "Unknown read feature operator: {}",
                    f.getOperator() as u8 as char
                ),
            )),
        }
    }
}

fn sequence(bytes: Option<&[u8]>) -> io::Result<&[u8]> {
    bytes.ok_or_else(|| {
        thrown::null_pointer(
            ErrorKind::InvalidData,
            "Cannot read the array length because \"b\" is null",
        )
    })
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}
