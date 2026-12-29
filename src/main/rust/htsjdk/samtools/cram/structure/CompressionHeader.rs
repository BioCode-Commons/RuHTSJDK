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

//! CRAM compression-header block with preservation, data-series and tag maps.
#![allow(non_snake_case)]
use super::{
    block::{Block, BlockContentType},
    compression_header_encoding_map::{
        invalid, read_descriptor, read_map, take, write_descriptor, write_map,
    },
    CRAMEncodingStrategy, CompressionHeaderEncodingMap, DataSeries, EncodingDescriptor,
    SubstitutionMatrix, TagKeyCache,
};
use crate::htsjdk::samtools::cram::thrown;
use crate::htsjdk::samtools::{
    cram::{
        common::CRAMVersion,
        compression::ExternalCompressor,
        io::{CramInput, ITF8},
        CRAMException,
    },
    util::decode_utf8,
};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind, Write},
    rc::Rc,
};

type Dictionary = Vec<Vec<Vec<u8>>>;

pub struct CompressionHeader {
    encoding_map: CompressionHeaderEncodingMap,
    ap_delta: bool,
    preserve_names: bool,
    reference_required: bool,
    tags: BTreeMap<i32, EncodingDescriptor>,
    matrix: Option<SubstitutionMatrix>,
    dictionary: Option<Dictionary>,
    cache: Option<TagKeyCache>,
}

/// The parts of a header that a record writer needs and that are the same for all containers. A
/// job can own them.
pub(crate) struct WriterHeader {
    series: BTreeMap<DataSeries, EncodingDescriptor>,
    ids: Vec<i32>,
    ap_delta: bool,
}
impl WriterHeader {
    pub(crate) fn of(map: &CompressionHeaderEncodingMap, ap_delta: bool) -> Self {
        Self {
            series: map.series(),
            ids: map.getExternalIDs(),
            ap_delta,
        }
    }
    /// A header whose external blocks have no compression.
    pub(crate) fn toHeader(&self) -> CompressionHeader {
        let map = CompressionHeaderEncodingMap::of_streams(self.series.clone(), &self.ids);
        CompressionHeader::withFlags(map, self.ap_delta, true, true)
    }
}

impl CompressionHeader {
    pub fn new() -> io::Result<Self> {
        Ok(Self::fromEncodingMap(CompressionHeaderEncodingMap::new(
            &CRAMEncodingStrategy::new(),
        )?))
    }
    pub fn fromEncodingMap(encoding_map: CompressionHeaderEncodingMap) -> Self {
        Self::withFlags(encoding_map, true, true, true)
    }
    pub fn withFlags(
        encoding_map: CompressionHeaderEncodingMap,
        ap_delta: bool,
        preserve_names: bool,
        reference_required: bool,
    ) -> Self {
        Self {
            encoding_map,
            ap_delta,
            preserve_names,
            reference_required,
            tags: BTreeMap::new(),
            matrix: None,
            dictionary: None,
            cache: None,
        }
    }
    pub fn fromInputStream(
        version: &CRAMVersion,
        input: &mut (impl CramInput + ?Sized),
    ) -> io::Result<Self> {
        Self::fromInputStreamWithWarning(version, input, CompressionHeaderEncodingMap::log)
    }
    pub fn fromInputStreamWithWarning(
        version: &CRAMVersion,
        input: &mut (impl CramInput + ?Sized),
        warn: impl FnMut(&str),
    ) -> io::Result<Self> {
        let block = Block::read(version, input)?;
        if block.getContentType() != BlockContentType::COMPRESSION_HEADER {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Compression header block expected, found: {}",
                    block.getContentType().name()
                ),
            ));
        }
        let mut inner = block.getRawContent()?;
        let mut ap = true;
        let mut names = true;
        let mut reference = true;
        let mut matrix = None;
        let mut dictionary = None;
        let bytes = read_map(&mut inner)?;
        let mut map = bytes.as_slice();
        let count = ITF8::readUnsignedITF8Buffer(&mut map)?;
        for _ in 0..count {
            match take(&mut map, 2)? {
                b"RN" => names = take(&mut map, 1)?[0] == 1,
                b"AP" => ap = take(&mut map, 1)?[0] == 1,
                b"RR" => reference = take(&mut map, 1)?[0] == 1,
                b"TD" => {
                    let n = ITF8::readUnsignedITF8Buffer(&mut map)?;
                    dictionary = Some(parse_dictionary(take(&mut map, n)?)?);
                }
                b"SM" => {
                    let raw = take(&mut map, SubstitutionMatrix::BASES_SIZE)?;
                    matrix = Some(SubstitutionMatrix::new(raw).map_err(invalid)?);
                }
                unknown => {
                    return Err(thrown::runtime(
                        ErrorKind::InvalidInput,
                        format!(
                            "Unknown preservation map key: {}",
                            decode_utf8(unknown.to_vec())
                        ),
                    ))
                }
            }
        }
        let (Some(matrix), Some(dictionary)) = (matrix, dictionary) else {
            return Err(io::Error::new(ErrorKind::InvalidData,CRAMException::withMessage(
                "substitution matrix and tag ID dictionary must be present in the compression header"
            )));
        };
        let encoding_map =
            CompressionHeaderEncodingMap::fromInputStreamWithWarning(&mut inner, warn)?;
        let mut header = Self::withFlags(encoding_map, ap, names, reference);
        header.setSubstitutionMatrix(matrix);
        header.setTagIdDictionary(dictionary)?;
        let bytes = read_map(&mut inner)?;
        let mut map = bytes.as_slice();
        let count = ITF8::readUnsignedITF8Buffer(&mut map)?;
        for _ in 0..count {
            let key = ITF8::readUnsignedITF8Buffer(&mut map)?;
            header.tags.insert(key, read_descriptor(&mut map)?);
        }
        Ok(header)
    }
    pub fn write(&self, version: &CRAMVersion, out: &mut (impl Write + ?Sized)) -> io::Result<()> {
        let matrix=self.matrix.as_ref().ok_or_else(||thrown::null_pointer(ErrorKind::InvalidInput, "Cannot invoke \"htsjdk.samtools.cram.structure.SubstitutionMatrix.getEncodedMatrix()\" because \"this.substitutionMatrix\" is null"))?;
        let dictionary = self.dictionary.as_deref().ok_or_else(|| {
            thrown::null_pointer(
                ErrorKind::InvalidInput,
                "Cannot read the array length because \"<local2>\" is null",
            )
        })?;
        let mut inner = Vec::new();
        let mut map = Vec::with_capacity(16 * 1024);
        ITF8::writeUnsignedITF8(5, &mut map)?;
        map.extend_from_slice(b"RN");
        map.push(self.preserve_names as u8);
        map.extend_from_slice(b"AP");
        map.push(self.ap_delta as u8);
        map.extend_from_slice(b"RR");
        map.push(self.reference_required as u8);
        map.extend_from_slice(b"SM");
        map.extend_from_slice(matrix.getEncodedMatrix());
        map.extend_from_slice(b"TD");
        let size = dictionary
            .iter()
            .fold(dictionary.len() as i32, |total, row| {
                row.iter()
                    .fold(total, |n, id| n.wrapping_add(id.len() as i32))
            });
        if size < 0 {
            return Err(thrown::negative_size(
                ErrorKind::InvalidInput,
                size.to_string(),
            ));
        }
        ITF8::writeUnsignedITF8(size, &mut map)?;
        for row in dictionary {
            for id in row {
                map.extend_from_slice(id);
            }
            map.push(0);
        }
        write_map(&mut inner, &map)?;
        self.encoding_map.write(&mut inner)?;
        map.clear();
        ITF8::writeUnsignedITF8(self.tags.len() as i32, &mut map)?;
        for (&key, descriptor) in &self.tags {
            ITF8::writeUnsignedITF8(key, &mut map)?;
            write_descriptor(&mut map, descriptor)?;
        }
        write_map(&mut inner, &map)?;
        Block::createRawCompressionHeaderBlock(inner)?.write(version, out)
    }
    pub fn getEncodingMap(&self) -> &CompressionHeaderEncodingMap {
        &self.encoding_map
    }
    pub fn getEncodingMapMut(&mut self) -> &mut CompressionHeaderEncodingMap {
        &mut self.encoding_map
    }
    pub fn isAPDelta(&self) -> bool {
        self.ap_delta
    }
    pub fn isPreserveReadNames(&self) -> bool {
        self.preserve_names
    }
    pub fn isReferenceRequired(&self) -> bool {
        self.reference_required
    }
    pub fn getTagEncodingMap(&self) -> &BTreeMap<i32, EncodingDescriptor> {
        &self.tags
    }
    pub fn getTagEncodingMapMut(&mut self) -> &mut BTreeMap<i32, EncodingDescriptor> {
        &mut self.tags
    }
    pub fn getSubstitutionMatrix(&self) -> Option<&SubstitutionMatrix> {
        self.matrix.as_ref()
    }
    pub fn getSubstitutionMatrixMut(&mut self) -> Option<&mut SubstitutionMatrix> {
        self.matrix.as_mut()
    }
    pub fn setSubstitutionMatrix(&mut self, matrix: impl Into<Option<SubstitutionMatrix>>) {
        self.matrix = matrix.into();
    }
    pub fn getTagIDDictionary(&self) -> Option<&[Vec<Vec<u8>>]> {
        self.dictionary.as_deref()
    }
    /// In-place edits leave the key cache unchanged. Call setTagIdDictionary
    /// to replace the dictionary and rebuild the cache together.
    pub fn getTagIDDictionaryMut(&mut self) -> Option<&mut [Vec<Vec<u8>>]> {
        self.dictionary.as_deref_mut()
    }
    pub fn setTagIdDictionary(
        &mut self,
        dictionary: impl Into<Option<Dictionary>>,
    ) -> io::Result<()> {
        self.dictionary = dictionary.into();
        let rows = self.dictionary.as_ref().ok_or_else(|| {
            thrown::null_pointer(
                ErrorKind::InvalidInput,
                "Cannot read the array length because \"<local3>\" is null",
            )
        })?;
        self.cache = Some(TagKeyCache::new::<Vec<u8>>(rows).map_err(invalid)?);
        Ok(())
    }
    pub fn getTagKeyCache(&self) -> Option<&TagKeyCache> {
        self.cache.as_ref()
    }
    pub fn addTagEncoding(
        &mut self,
        id: i32,
        compressor: Rc<dyn ExternalCompressor>,
        params: EncodingDescriptor,
    ) -> io::Result<()> {
        self.encoding_map.putTagBlockCompression(id, compressor)?;
        self.tags.insert(id, params);
        Ok(())
    }
}

fn parse_dictionary(bytes: &[u8]) -> io::Result<Dictionary> {
    let mut dictionary = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let mut row = Vec::new();
        loop {
            let Some(&first) = bytes.get(i) else {
                return Err(thrown::array_index(
                    ErrorKind::InvalidInput,
                    format!("Index {i} out of bounds for length {}", bytes.len()),
                ));
            };
            if first == 0 {
                i += 1;
                break;
            }
            // Java copyOfRange pads a partial three-byte key. The next loop
            // condition then reports the index of the missing separator.
            if let Some(key) = bytes.get(i..i + 3) {
                row.push(key.to_vec());
            }
            i += 3;
        }
        dictionary.push(row);
    }
    Ok(dictionary)
}
