//! HTSJDK CRAM writing profiles. Series assignments and trial order here
//! follow the executable tables, including the SMALL profile overrides.
#![allow(non_snake_case)]

use super::super::{
    common::{CRAMVersion, CramVersions},
    compression::{range::RangeParams, rans::RANSOrder},
};
use super::{
    block::BlockCompressionMethod as Method, data_series_type::structure_enum,
    CRAMEncodingStrategy, CompressorDescriptor as Descriptor, CompressorMap, DataSeries,
    TrialCandidatesMap,
};

structure_enum!(
    CRAMCompressionProfile,
    "htsjdk.samtools.cram.structure",
    FAST,
    NORMAL,
    SMALL,
    ARCHIVE,
);

impl CRAMCompressionProfile {
    pub fn valueOfCaseInsensitive<'a>(name: impl Into<Option<&'a str>>) -> Result<Self, String> {
        let name = name.into().unwrap_or("null");
        // Java equalsIgnoreCase also equates ASCII i with both dotted and
        // dotless I, and ASCII s with the long s.
        let folded: String = name
            .chars()
            .map(|c| match c {
                'İ' | 'ı' => 'I',
                'ſ' => 'S',
                other => other.to_ascii_uppercase(),
            })
            .collect();
        Self::valueOf(&folded).map_err(|_|format!(
            "Unknown CRAM compression profile: {name}. Must be one of: fast, normal, small, archive"))
    }
    fn settings(self) -> (CRAMVersion, i32, i32) {
        match self {
            Self::FAST => (CramVersions::CRAM_v3, 1, 10_000),
            Self::NORMAL => (CramVersions::CRAM_v3_1, 5, 10_000),
            Self::SMALL => (CramVersions::CRAM_v3_1, 6, 25_000),
            Self::ARCHIVE => (CramVersions::CRAM_v3_1, 7, 100_000),
        }
    }
    pub fn toStrategy(self) -> CRAMEncodingStrategy {
        self.strategy()
    }
    pub(super) fn strategy<M>(self) -> CRAMEncodingStrategy<M> {
        let mut result = CRAMEncodingStrategy::unconfigured();
        self.applyTo(&mut result)
            .expect("Built-in CRAM profile has valid slice and compression settings");
        result
    }
    /// Apply setters in Java order. A minimum larger than this profile's
    /// slice size fails after the version and gzip level have been updated.
    pub fn applyTo<M>(self, strategy: &mut CRAMEncodingStrategy<M>) -> Result<(), String> {
        let (version, level, reads) = self.settings();
        strategy
            .setCramVersion(version)?
            .setGZIPCompressionLevel(level)?
            .setReadsPerSlice(reads)?
            .setCompressorMap(&self.buildCompressorMap(level))?
            .setTrialCandidatesMap(self.buildTrialCandidatesMap(level).as_ref());
        Ok(())
    }

    fn getWrittenDataSeries() -> &'static [DataSeries] {
        use DataSeries::*;
        &[
            AP_AlignmentPositionOffset,
            BA_Base,
            BF_BitFlags,
            BS_BaseSubstitutionCode,
            CF_CompressionBitFlags,
            DL_DeletionLength,
            FC_FeatureCode,
            FN_NumberOfReadFeatures,
            FP_FeaturePosition,
            HC_HardClip,
            IN_Insertion,
            MF_MateBitFlags,
            MQ_MappingQualityScore,
            NF_RecordsToNextFragment,
            NP_NextFragmentAlignmentStart,
            NS_NextFragmentReferenceSequenceID,
            PD_padding,
            QS_QualityScore,
            RG_ReadGroup,
            RI_RefId,
            RL_ReadLength,
            RN_ReadName,
            RS_RefSkip,
            SC_SoftClip,
            TL_TagIdList,
            TS_InsertSize,
        ]
    }
    fn buildCompressorMap(self, level: i32) -> CompressorMap {
        let mut map = CompressorMap::new();
        match self {
            Self::FAST => self.buildFastMap(&mut map, level),
            Self::NORMAL => self.buildNormalMap(&mut map, level),
            Self::SMALL => self.buildSmallMap(&mut map, level),
            Self::ARCHIVE => self.buildArchiveMap(&mut map, level),
        }
        map
    }
    fn buildFastMap(self, map: &mut CompressorMap, level: i32) {
        let gzip = Descriptor::withArg(Method::GZIP, level);
        for &series in Self::getWrittenDataSeries() {
            map.insert(series, gzip);
        }
    }
    fn buildNormalMap(self, map: &mut CompressorMap, level: i32) {
        use DataSeries::*;
        let gzip = Descriptor::withArg(Method::GZIP, level);
        for &series in Self::getWrittenDataSeries() {
            let descriptor = match series {
                AP_AlignmentPositionOffset | RI_RefId => {
                    Descriptor::withArg(Method::RANSNx16, RANSOrder::ZERO.ordinal())
                }
                BA_Base
                | BF_BitFlags
                | BS_BaseSubstitutionCode
                | CF_CompressionBitFlags
                | FC_FeatureCode
                | FN_NumberOfReadFeatures
                | MF_MateBitFlags
                | MQ_MappingQualityScore
                | NS_NextFragmentReferenceSequenceID
                | RG_ReadGroup
                | RL_ReadLength
                | TL_TagIdList
                | TS_InsertSize => Descriptor::withArg(Method::RANSNx16, RANSOrder::ONE.ordinal()),
                QS_QualityScore => Descriptor::new(Method::FQZCOMP),
                RN_ReadName => Descriptor::new(Method::NAME_TOKENISER),
                _ => gzip,
            };
            map.insert(series, descriptor);
        }
    }
    fn buildSmallMap(self, map: &mut CompressorMap, level: i32) {
        self.buildNormalMap(map, level);
    }
    fn buildArchiveMap(self, map: &mut CompressorMap, level: i32) {
        self.buildNormalMap(map, level);
    }

    fn buildTrialCandidatesMap(self, level: i32) -> Option<TrialCandidatesMap> {
        use DataSeries::*;
        if !matches!(self, Self::ARCHIVE | Self::SMALL) {
            return None;
        }
        let bzip = Descriptor::new(Method::BZIP2);
        let gzip = Descriptor::withArg(Method::GZIP, level);
        let rans = Descriptor::withArg(Method::RANSNx16, RANSOrder::ONE.ordinal());
        let mut trials = TrialCandidatesMap::new();
        for &series in DataSeries::values() {
            let order = match series {
                BA_Base
                | BF_BitFlags
                | CF_CompressionBitFlags
                | NS_NextFragmentReferenceSequenceID
                | RG_ReadGroup
                | RL_ReadLength
                | TS_InsertSize => RangeParams::ORDER_FLAG_MASK,
                AP_AlignmentPositionOffset | RI_RefId => 0,
                BS_BaseSubstitutionCode
                | DL_DeletionLength
                | FC_FeatureCode
                | FN_NumberOfReadFeatures
                | FP_FeaturePosition
                | HC_HardClip
                | MF_MateBitFlags
                | MQ_MappingQualityScore
                | NF_RecordsToNextFragment
                | NP_NextFragmentAlignmentStart
                | PD_padding
                | RS_RefSkip
                | TL_TagIdList => {
                    trials.insert(series, [bzip, rans].into());
                    continue;
                }
                IN_Insertion | SC_SoftClip if self == Self::SMALL => {
                    trials.insert(series, [bzip, rans].into());
                    continue;
                }
                _ => continue,
            };
            let candidates = if self == Self::ARCHIVE {
                [
                    Descriptor::withArg(Method::ADAPTIVE_ARITHMETIC, order),
                    bzip,
                    gzip,
                ]
                .into()
            } else {
                [bzip, gzip].into()
            };
            trials.insert(series, candidates);
        }
        Some(trials)
    }
}
