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

//! CRAM data series. The content IDs describe HTSJDK's defaults on write.
//! A decoder must look up the IDs in the file's own encoding map.
#![allow(non_camel_case_types, non_snake_case)]
use super::super::CRAMException;
use super::{data_series_type::structure_enum, DataSeriesType};

macro_rules! series {
    ($($variant:ident, $kind:ident, $name:literal, $id:literal;)+) => {
        structure_enum!(DataSeries, "htsjdk.samtools.cram.structure", $($variant),+);

        impl DataSeries {
            pub const fn getType(self) -> DataSeriesType {
                match self { $(Self::$variant => DataSeriesType::$kind),+ }
            }
            pub const fn getCanonicalName(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
            pub const fn getExternalBlockContentId(self) -> i32 {
                match self { $(Self::$variant => $id),+ }
            }
            pub fn byCanonicalName(name: &str) -> Result<Self, CRAMException> {
                match name {
                    $($name => Ok(Self::$variant),)+
                    _ if name.encode_utf16().count() != 2 => Err(CRAMException::withMessage(format!(
                        "Data Series Canonical Name should be exactly two characters: {name}"))),
                    _ => Err(CRAMException::withMessage(format!("Could not find Data Series Encoding for: {name}"))),
                }
            }
        }
    };
}

series! {
    BF_BitFlags, INT, "BF", 15;
    CF_CompressionBitFlags, INT, "CF", 16;
    RI_RefId, INT, "RI", 33;
    RL_ReadLength, INT, "RL", 25;
    AP_AlignmentPositionOffset, INT, "AP", 17;
    RG_ReadGroup, INT, "RG", 18;
    RN_ReadName, BYTE_ARRAY, "RN", 11;
    NF_RecordsToNextFragment, INT, "NF", 24;
    MF_MateBitFlags, INT, "MF", 21;
    NS_NextFragmentReferenceSequenceID, INT, "NS", 20;
    NP_NextFragmentAlignmentStart, INT, "NP", 23;
    TS_InsertSize, INT, "TS", 22;
    TL_TagIdList, INT, "TL", 32;
    // Retained for compatibility when reading older files.
    TC_TagCount, INT, "TC", 44;
    TN_TagNameAndType, INT, "TN", 39;
    MQ_MappingQualityScore, INT, "MQ", 19;
    FN_NumberOfReadFeatures, INT, "FN", 26;
    FP_FeaturePosition, INT, "FP", 28;
    FC_FeatureCode, BYTE, "FC", 27;
    BB_Bases, BYTE_ARRAY, "BB", 37;
    QQ_scores, BYTE_ARRAY, "QQ", 38;
    BA_Base, BYTE, "BA", 30;
    // Reader and writer may also use a BYTE_ARRAY codec for quality scores.
    QS_QualityScore, BYTE, "QS", 12;
    BS_BaseSubstitutionCode, BYTE, "BS", 31;
    IN_Insertion, BYTE_ARRAY, "IN", 13;
    DL_DeletionLength, INT, "DL", 29;
    RS_RefSkip, INT, "RS", 34;
    SC_SoftClip, BYTE_ARRAY, "SC", 14;
    PD_padding, INT, "PD", 35;
    HC_HardClip, INT, "HC", 36;
    // HTSJDK's extra test-only series.
    TM_TestMark, INT, "TM", 45;
    TV_TestMark, INT, "TV", 46;
}
