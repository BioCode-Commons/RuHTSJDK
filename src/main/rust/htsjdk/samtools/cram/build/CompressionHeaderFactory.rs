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

//! Build one compression header per container. The fixed data series and the
//! compressor trials survive across containers. Each header has its own tag
//! dictionary, tag descriptors and substitution matrix.
#![allow(non_snake_case)]

use super::container_job::{EncodedContainer, Plans};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{
    cram::{
        common::MutableInt,
        compression::{ExternalCompressor, TrialCompressor},
        encoding::{
            core::CanonicalHuffmanIntegerEncoding,
            external::{ByteArrayStopEncoding, ExternalByteArrayEncoding, ExternalIntegerEncoding},
            readfeatures::Substitution,
            ByteArrayLenEncoding, CRAMEncoding,
        },
        structure::{
            block::BlockCompressionMethod as Method, CRAMCompressionRecord as Record,
            CRAMEncodingStrategy as Strategy, CRAMReadFeature, CompressionHeader,
            CompressionHeaderEncodingMap as EncodingMap, CompressorCache, EncodingDescriptor,
            ReadTag, SliceBlocks, SliceOutline, SubstitutionMatrix, WriterHeader,
        },
    },
    SAMTagValue as Value,
};
use java_behavior::hash_map::JavaHashSet;
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    rc::Rc,
    sync::{Arc, Mutex},
};

type Compressor = Rc<dyn ExternalCompressor>;
type Dictionary = Vec<Vec<Vec<u8>>>;

/// Inclusive range of encoded value lengths. An absent ID retains both
/// integer sentinels, even when the type byte is unrecognized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ByteSizeRange {
    pub min: i32,
    pub max: i32,
}
impl Default for ByteSizeRange {
    fn default() -> Self {
        Self {
            min: i32::MAX,
            max: i32::MIN,
        }
    }
}
impl ByteSizeRange {
    fn observe(&mut self, size: i32) {
        self.min = self.min.min(size);
        self.max = self.max.max(size);
    }
}

pub struct CompressionHeaderFactory<M = ()> {
    strategy: Strategy<M>,
    map: EncodingMap,
    trials: BTreeMap<i32, Compressor>,
    descriptors: BTreeMap<i32, EncodingDescriptor>,
    scratch: Vec<u8>,
}

impl CompressionHeaderFactory {
    pub const BYTE_SPACE_SIZE: i32 = 256;
    pub const ALL_BYTES_USED: i32 = -1;

    pub fn new(strategy: Strategy) -> io::Result<Self> {
        let map = EncodingMap::new(&strategy)?;
        Ok(Self::from_parts(strategy, map))
    }

    /// Use the map attached to a typed strategy, falling back to the profile
    /// if it has no custom map. The strategy and all headers keep live aliases.
    pub fn withCustomEncodingMap(
        strategy: Strategy<EncodingMap>,
    ) -> io::Result<CompressionHeaderFactory<EncodingMap>> {
        let map = match strategy.getCustomCompressionHeaderEncodingMap() {
            Some(map) => map.clone(),
            None => EncodingMap::new(&strategy)?,
        };
        Ok(CompressionHeaderFactory::from_parts(strategy, map))
    }

    pub fn updateSubstitutionCodes(
        records: &mut [Record],
        matrix: &SubstitutionMatrix,
    ) -> io::Result<()> {
        for record in records {
            for feature in record.getReadFeaturesMut() {
                if let CRAMReadFeature::Substitution(s) = feature {
                    if i32::from(s.getCode()) == Substitution::NO_CODE {
                        s.setCode(
                            matrix
                                .code(s.getReferenceBase(), s.getBase())
                                .map_err(invalid)?,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    pub const fn getTagType(id: i32) -> i8 {
        id as i8
    }

    pub fn getByteSizeRangeOfTagValues(records: &[Record], id: i32) -> io::Result<ByteSizeRange> {
        let mut range = ByteSizeRange::default();
        for tag in values(records, id) {
            range.observe(Self::getTagValueByteSize(
                Self::getTagType(id),
                tag.getValue(),
            )?);
        }
        Ok(range)
    }

    pub fn getUnusedByte(bytes: &[u8]) -> i32 {
        let mut used = [false; Self::BYTE_SPACE_SIZE as usize];
        for &byte in bytes {
            used[byte as usize] = true;
        }
        used.iter()
            .position(|&b| !b)
            .map_or(Self::ALL_BYTES_USED, |b| b as i32)
    }

    pub fn getTagValueByteSize(kind: i8, value: &Value) -> io::Result<i32> {
        match kind as u8 {
            b'A' | b'c' | b'C' => Ok(1),
            b's' | b'S' => Ok(2),
            b'I' | b'i' | b'f' => Ok(4),
            b'Z' => match value {
                Value::String(s) => Ok((s.encode_utf16().count() as i32).wrapping_add(1)),
                _ => {
                    let class = value.className();
                    Err(thrown::cast(ErrorKind::InvalidData, format!("class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')")))
                }
            },
            b'B' => {
                let (length, width) = match value {
                    Value::ByteArray(v) => (v.len(), 1),
                    Value::ShortArray(v) => (v.len(), 2),
                    Value::IntArray(v) => (v.len(), 4),
                    Value::FloatArray(v) => (v.len(), 4),
                    _ => {
                        return Err(thrown::runtime(
                            ErrorKind::InvalidData,
                            format!("Unknown tag array class: class {}", value.className()),
                        ))
                    }
                };
                Ok((length as i32).wrapping_mul(width).wrapping_add(5))
            }
            _ => Err(unknown_type(kind)),
        }
    }
}

impl<M> CompressionHeaderFactory<M> {
    fn from_parts(strategy: Strategy<M>, map: EncodingMap) -> Self {
        Self {
            strategy,
            map,
            trials: BTreeMap::new(),
            descriptors: BTreeMap::new(),
            scratch: Vec::new(),
        }
    }

    // Equivalence: EQH-CRAM-POOL
    /// What a job computes instead of the compressors, if that is possible. `ahead` is the largest
    /// number of slices that are settled before one of this job.
    pub(super) fn plans(&self, ahead: i32) -> Option<Plans> {
        self.map.plans(ahead)
    }
    pub(super) fn writer_header(&self, coordinate_sorted: bool) -> WriterHeader {
        WriterHeader::of(&self.map, coordinate_sorted)
    }

    // Equivalence: EQH-CRAM-POOL
    /// The header that `createCompressionHeader` makes for this container, and its slices with
    /// the blocks that the compressors choose from the results of the job.
    pub(super) fn adopt(
        &mut self,
        container: EncodedContainer,
        coordinate_sorted: bool,
    ) -> io::Result<(CompressionHeader, Vec<(SliceOutline, SliceBlocks)>)> {
        let mut header =
            CompressionHeader::withFlags(self.map.clone(), coordinate_sorted, true, true);
        header.setTagIdDictionary(container.dictionary)?;
        for (id, descriptor) in container.tags {
            header.addTagEncoding(id, self.trial_compressor(id)?, descriptor)?;
        }
        header.setSubstitutionMatrix(container.matrix);
        let mut slices = Vec::with_capacity(container.slices.len());
        for mut slice in container.slices {
            let ids = self.map.getExternalIDs().into_iter();
            let blocks = ids.map(|id| match slice.external.remove(&id) {
                Some(block) => {
                    let plan = &container.plans[&id];
                    self.map.settle(id, plan, block.raw_length, block.results)
                }
                None => self.map.createCompressedBlockForStream(None, id, &[]),
            });
            let blocks = blocks.collect::<io::Result<Vec<_>>>()?;
            slices.push((slice.outline, SliceBlocks::new(slice.core, blocks)?));
        }
        Ok((header, slices))
    }

    pub fn getEncodingStrategy(&self) -> &Strategy<M> {
        &self.strategy
    }

    pub fn getEncodingStrategyMut(&mut self) -> &mut Strategy<M> {
        &mut self.strategy
    }

    pub fn createCompressionHeader(
        &mut self,
        records: &mut [Record],
        coordinate_sorted: bool,
    ) -> io::Result<CompressionHeader> {
        let mut header =
            CompressionHeader::withFlags(self.map.clone(), coordinate_sorted, true, true);
        let (dictionary, ids) = tag_dictionary(records)?;
        header.setTagIdDictionary(dictionary)?;
        for id in ids {
            let compressor = self.trial_compressor(id)?;
            if let Some(descriptor) = self.descriptors.get(&id) {
                header.addTagEncoding(id, compressor, descriptor.clone())?;
            } else {
                let descriptor = descriptor(records, id, &mut self.scratch)?;
                header.addTagEncoding(id, compressor, descriptor.clone())?;
                self.descriptors.insert(id, descriptor);
            }
        }
        header.setSubstitutionMatrix(substitution_matrix(records)?);
        // Java clears this cache only after every step succeeds. In particular
        // the next call can reuse a descriptor left by a failed construction.
        self.descriptors.clear();
        Ok(header)
    }

    pub fn getDataForTag(&mut self, records: &[Record], id: i32) -> io::Result<Vec<u8>> {
        self.scratch.clear();
        for tag in values(records, id) {
            self.scratch
                .extend_from_slice(&tag.getValueAsByteArray().map_err(invalid)?);
        }
        Ok(self.scratch.clone())
    }

    fn trial_compressor(&mut self, id: i32) -> io::Result<Compressor> {
        if let Some(codec) = self.trials.get(&id) {
            return Ok(Rc::clone(codec));
        }
        let mut cache = CompressorCache::new();
        let codecs = tag_codecs(id, self.strategy.getGZIPCompressionLevel()).into_iter();
        let candidates = codecs.map(|(method, arg)| cache.getCompressorForMethod(method, arg));
        let candidates = candidates.collect::<io::Result<_>>()?;
        let trial: Compressor = Rc::new(TrialCompressor::new(candidates)?);
        self.trials.insert(id, Rc::clone(&trial));
        Ok(trial)
    }
}

/// The arguments of `getCompressorForMethod` for the candidates of a tag.
pub(super) fn tag_codecs(id: i32, gzip_level: i32) -> Vec<(Method, i32)> {
    let mut codecs = vec![(Method::GZIP, gzip_level), (Method::RANSNx16, 0)];
    if matches!(id.to_be_bytes(), [_, b'S' | b'X', b'A', _]) {
        codecs.push((Method::BZIP2, <dyn ExternalCompressor>::NO_COMPRESSION_ARG));
    }
    codecs
}

/// The matrix for the substitutions of these records, which get their codes from it.
pub(super) fn substitution_matrix(records: &mut [Record]) -> io::Result<SubstitutionMatrix> {
    let features = records.iter().flat_map(Record::getReadFeatures);
    let substitutions = features.filter_map(|feature| match feature {
        CRAMReadFeature::Substitution(s) => Some(s),
        _ => None,
    });
    let matrix = SubstitutionMatrix::fromSubstitutions(substitutions).map_err(invalid)?;
    CompressionHeaderFactory::updateSubstitutionCodes(records, &matrix)?;
    Ok(matrix)
}

pub(super) fn descriptor(
    records: &[Record],
    id: i32,
    scratch: &mut Vec<u8>,
) -> io::Result<EncodingDescriptor> {
    match id as u8 {
        b'A' | b'c' | b'C' => fixed_width(1, id),
        b's' | b'S' => fixed_width(2, id),
        b'I' | b'i' | b'f' => fixed_width(4, id),
        b'Z' => ByteArrayStopEncoding::new(b'\t' as i8, id).toEncodingDescriptor(),
        b'B' => {
            scratch.clear();
            let mut range = ByteSizeRange::default();
            for tag in values(records, id) {
                range.observe(CompressionHeaderFactory::getTagValueByteSize(
                    id as i8,
                    tag.getValue(),
                )?);
                scratch.extend_from_slice(&tag.getValueAsByteArray().map_err(invalid)?);
            }
            if range.min == range.max {
                return fixed_width(range.min, id);
            }
            if range.min > 100 {
                let unused = CompressionHeaderFactory::getUnusedByte(scratch);
                if unused > CompressionHeaderFactory::ALL_BYTES_USED {
                    return ByteArrayStopEncoding::new(unused as i8, id).toEncodingDescriptor();
                }
            }
            ByteArrayLenEncoding::new(
                ExternalIntegerEncoding::new(id),
                ExternalByteArrayEncoding::new(id),
            )
            .toEncodingDescriptor()
        }
        _ => Err(unknown_type(id as i8)),
    }
}

fn fixed_width(width: i32, id: i32) -> io::Result<EncodingDescriptor> {
    // A single Huffman symbol consumes no bits from the core stream.
    ByteArrayLenEncoding::new(
        CanonicalHuffmanIntegerEncoding::new([width], [0]),
        ExternalByteArrayEncoding::new(id),
    )
    .toEncodingDescriptor()
}

fn values(records: &[Record], id: i32) -> impl Iterator<Item = &ReadTag> {
    records
        .iter()
        .flat_map(|record| record.getTags().unwrap_or_default())
        .filter(move |tag| tag.keyType3BytesAsInt == id)
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}

fn unknown_type(kind: i8) -> io::Error {
    let symbol = char::from_u32(kind as u16 as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
    thrown::argument(
        ErrorKind::InvalidData,
        format!("Unknown tag type: {symbol}"),
    )
}
// Equivalence: EQH-CRAM-DICTIONARY
/// Java's dictionary comparator uses length before signed byte order.
/// Sorting each record's tags and assigning a shared MutableInt are visible
/// effects even when a later encoding step rejects one of the values.
pub(super) fn tag_dictionary(records: &mut [Record]) -> io::Result<(Dictionary, Vec<i32>)> {
    let mut rows = BTreeMap::new();
    rows.insert(
        (0, Vec::<i8>::new()),
        Arc::new(Mutex::new(MutableInt::new())),
    );
    let mut ids = JavaHashSet::new();
    // Only the first occurrence of each row needs permanent storage.
    let mut key = (0, Vec::new());
    for record in records {
        let row = &mut key.1;
        row.clear();
        if let Some(tags) = record.getTagsMut() {
            tags.sort_by_key(|t| t.keyType3BytesAsInt);
            row.reserve(tags.len() * 3);
            for tag in tags {
                // Use the actual spelling, even if a caller has changed
                // the public integer ID. Avoid formatting a temporary string.
                let mut units = tag.getKey().encode_utf16();
                let mut kind = [0; 2];
                let mut tail = tag.getType().encode_utf16(&mut kind).iter();
                for n in 0..3 {
                    let unit = units
                        .next()
                        .or_else(|| tail.next().copied())
                        .ok_or_else(|| {
                            thrown::array_index(
                                ErrorKind::InvalidData,
                                format!("Index {n} out of bounds for length {n}"),
                            )
                        })?;
                    row.push(unit as i8);
                }
                ids.add(tag.keyType3BytesAsInt);
            }
        }
        key.0 = row.len();
        let index = if let Some(index) = rows.get(&key) {
            index
        } else {
            rows.entry(std::mem::take(&mut key)).or_default()
        };
        index
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .incrementValue(1);
        record.setTagIdsIndex(Arc::clone(index));
    }
    let mut dictionary = Vec::with_capacity(rows.len());
    for (i, ((_, row), index)) in rows.into_iter().enumerate() {
        index.lock().unwrap_or_else(|e| e.into_inner()).value = i as i32;
        dictionary.push(
            row.as_chunks::<3>()
                .0
                .iter()
                .map(|key| vec![key[0] as u8, key[1] as u8, key[2] as u8])
                .collect(),
        );
    }

    // The order is visible if an invalid tag interrupts the registration of
    // compressors in the shared map.
    Ok((dictionary, ids.into_iter().collect()))
}
