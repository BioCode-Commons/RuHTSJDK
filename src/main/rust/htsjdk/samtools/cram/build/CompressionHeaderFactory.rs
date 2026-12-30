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
            ReadTag, SubstitutionMatrix,
        },
    },
    SAMTagValue as Value,
};
use std::{
    collections::{BTreeMap, HashSet},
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
                    Err(invalid(format!("class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')")))
                }
            },
            b'B' => {
                let (length, width) = match value {
                    Value::ByteArray(v) => (v.len(), 1),
                    Value::ShortArray(v) => (v.len(), 2),
                    Value::IntArray(v) => (v.len(), 4),
                    Value::FloatArray(v) => (v.len(), 4),
                    _ => {
                        return Err(invalid(format!(
                            "Unknown tag array class: class {}",
                            value.className()
                        )))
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
        }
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
        let (dictionary, ids) = buildTagIdDictionary(records)?;
        header.setTagIdDictionary(dictionary)?;
        self.buildTagEncodings(records, &mut header, ids)?;
        let matrix = SubstitutionMatrix::fromSubstitutions(
            records
                .iter()
                .flat_map(Record::getReadFeatures)
                .filter_map(|feature| match feature {
                    CRAMReadFeature::Substitution(s) => Some(s),
                    _ => None,
                }),
        )
        .map_err(invalid)?;
        CompressionHeaderFactory::updateSubstitutionCodes(records, &matrix)?;
        header.setSubstitutionMatrix(matrix);
        // Java clears this cache only after every step succeeds. In particular
        // the next call can reuse a descriptor left by a failed construction.
        self.descriptors.clear();
        Ok(header)
    }

    fn buildTagEncodings(
        &mut self,
        records: &[Record],
        header: &mut CompressionHeader,
        ids: Vec<i32>,
    ) -> io::Result<()> {
        for id in ids {
            let compressor = self.getTagTrialCompressor(id)?;
            if let Some(descriptor) = self.descriptors.get(&id) {
                header.addTagEncoding(id, compressor, descriptor.clone())?;
            } else {
                let descriptor = self.buildEncodingForTag(records, id)?;
                header.addTagEncoding(id, compressor, descriptor.clone())?;
                self.descriptors.insert(id, descriptor);
            }
        }
        Ok(())
    }

    pub fn getDataForTag(&mut self, records: &[Record], id: i32) -> io::Result<Vec<u8>> {
        // The caller owns the resulting bytes. No second full-size buffer
        // needs to survive the return or a failure partway through the tags.
        let mut bytes = Vec::new();
        for tag in values(records, id) {
            bytes.extend_from_slice(&tag.getValueAsByteArray().map_err(invalid)?);
        }
        Ok(bytes)
    }

    fn getTagTrialCompressor(&mut self, id: i32) -> io::Result<Compressor> {
        if let Some(codec) = self.trials.get(&id) {
            return Ok(Rc::clone(codec));
        }
        let mut cache = CompressorCache::new();
        let mut candidates = vec![
            cache.getCompressorForMethod(Method::GZIP, self.strategy.getGZIPCompressionLevel())?,
            cache.getCompressorForMethod(Method::RANSNx16, 0)?,
        ];
        if matches!(id.to_be_bytes(), [_, b'S' | b'X', b'A', _]) {
            candidates.push(cache.getCompressorForMethod(
                Method::BZIP2,
                <dyn ExternalCompressor>::NO_COMPRESSION_ARG,
            )?);
        }
        let trial: Compressor = Rc::new(TrialCompressor::new(candidates)?);
        self.trials.insert(id, Rc::clone(&trial));
        Ok(trial)
    }

    fn buildEncodingForTag(
        &mut self,
        records: &[Record],
        id: i32,
    ) -> io::Result<EncodingDescriptor> {
        match id as u8 {
            b'A' | b'c' | b'C' => buildTagEncodingForSize(1, id),
            b's' | b'S' => buildTagEncodingForSize(2, id),
            b'I' | b'i' | b'f' => buildTagEncodingForSize(4, id),
            b'Z' => ByteArrayStopEncoding::new(b'\t' as i8, id).toEncodingDescriptor(),
            b'B' => self.buildEncodingForVariableLengthTag(records, id),
            _ => Err(unknown_type(id as i8)),
        }
    }
    fn buildEncodingForVariableLengthTag(
        &mut self,
        records: &[Record],
        id: i32,
    ) -> io::Result<EncodingDescriptor> {
        let mut range = ByteSizeRange::default();
        // A variable array can use a stop byte only when *all* values exceed
        // 100 bytes. Track occupancy instead of concatenating every payload.
        // Preserve serialization and its errors in the original record order.
        let mut used = [false; 256];
        let mut first_unused = 0;
        for tag in values(records, id) {
            range.observe(CompressionHeaderFactory::getTagValueByteSize(
                id as i8,
                tag.getValue(),
            )?);
            let bytes = tag.getValueAsByteArray().map_err(invalid)?;
            if range.min > 100 && first_unused < used.len() {
                for byte in bytes {
                    used[usize::from(byte)] = true;
                }
                while first_unused < used.len() && used[first_unused] {
                    first_unused += 1;
                }
            }
        }
        if range.min == range.max {
            return buildTagEncodingForSize(range.min, id);
        }
        if range.min > 100 && first_unused < used.len() {
            return ByteArrayStopEncoding::new(first_unused as i8, id).toEncodingDescriptor();
        }
        ByteArrayLenEncoding::new(
            ExternalIntegerEncoding::new(id),
            ExternalByteArrayEncoding::new(id),
        )
        .toEncodingDescriptor()
    }
}

fn buildTagEncodingForSize(width: i32, id: i32) -> io::Result<EncodingDescriptor> {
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

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error.to_string())
}

fn unknown_type(kind: i8) -> io::Error {
    let symbol = char::from_u32(kind as u16 as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
    invalid(format!("Unknown tag type: {symbol}"))
}
/// Java's dictionary comparator uses length before signed byte order.
/// Sorting each record's tags and assigning a shared MutableInt are visible
/// effects even when a later encoding step rejects one of the values.
fn buildTagIdDictionary(records: &mut [Record]) -> io::Result<(Dictionary, Vec<i32>)> {
    let mut rows = BTreeMap::new();
    rows.insert(
        (0, Vec::<i8>::new()),
        Arc::new(Mutex::new(MutableInt::new())),
    );
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for record in records {
        let mut row = Vec::new();
        if let Some(tags) = record.getTagsMut() {
            tags.sort_by_key(|t| t.keyType3BytesAsInt);
            row.reserve(tags.len() * 3);
            for tag in tags {
                let mut key = tag.keyType3Bytes.encode_utf16();
                for n in 0..3 {
                    let unit = key.next().ok_or_else(|| {
                        invalid(format!("Index {n} out of bounds for length {n}"))
                    })?;
                    row.push(unit as i8);
                }
                if seen.insert(tag.keyType3BytesAsInt) {
                    ids.push(tag.keyType3BytesAsInt);
                }
            }
        }
        let index = rows.entry((row.len(), row)).or_default();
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

    order_tag_ids(&mut ids);
    Ok((dictionary, ids))
}

fn tag_hash(id: i32) -> i32 {
    id ^ ((id as u32 >> 16) as i32)
}

// HashSet iteration controls the first invalid tag, and which trial compressors
// remain registered after an error. Ordinary bins preserve insertion order.
// A ninth entry in a bin can force an early resize even at low global load.
fn order_tag_ids(ids: &mut Vec<i32>) {
    let mut counts = [0u8; 16];
    for &id in ids.iter() {
        let count = &mut counts[(tag_hash(id) as usize) & 15];
        *count += 1;
        if *count > 8 {
            order_colliding_ids(ids);
            return;
        }
    }
    let mut capacity = 16;
    while ids.len() > capacity / 4 * 3 {
        capacity *= 2;
    }
    ids.sort_by_key(|&id| tag_hash(id) as usize & (capacity - 1));
}

#[derive(Default)]
struct TagBucket {
    ids: Vec<i32>,
    tree: Option<Box<CollisionTree>>,
}
impl TagBucket {
    fn treeify(&mut self) {
        let mut tree = CollisionTree::new();
        for &id in &self.ids {
            tree.insert(tag_hash(id), id);
        }
        self.tree = Some(Box::new(tree));
        self.front();
    }
    fn front(&mut self) {
        if let Some(tree) = &self.tree {
            let root = tree.nodes[tree.root].entry;
            let at = self
                .ids
                .iter()
                .position(|x| *x == root)
                .expect("tree root in bucket");
            self.ids[..=at].rotate_right(1);
        }
    }
    fn push(&mut self, id: i32, capacity: usize) -> bool {
        if let Some(tree) = &mut self.tree {
            let parent = tree.insert(tag_hash(id), id);
            let at = self
                .ids
                .iter()
                .position(|x| *x == parent)
                .expect("tree parent in bucket");
            self.ids.insert(at + 1, id);
            self.front();
        } else {
            self.ids.push(id);
            if self.ids.len() > 8 {
                if capacity < 64 {
                    return true;
                }
                self.treeify();
            }
        }
        false
    }
}

// Java splits a tree bin by the next hash bit. A partition of at most six
// entries becomes a list, and an unsplit larger partition keeps its tree.
fn order_colliding_ids(ids: &mut Vec<i32>) {
    let mut bins: Vec<TagBucket> = (0..16).map(|_| TagBucket::default()).collect();
    for (index, &id) in ids.iter().enumerate() {
        let n = bins.len();
        let resize = bins[tag_hash(id) as usize & (n - 1)].push(id, n);
        if resize || index + 1 > n / 4 * 3 {
            bins.resize_with(2 * n, TagBucket::default);
            for slot in 0..n {
                if bins[slot].ids.is_empty() {
                    continue;
                }
                let mut bin = std::mem::take(&mut bins[slot]);
                let (low, high): (Vec<_>, Vec<_>) = bin
                    .ids
                    .into_iter()
                    .partition(|id| tag_hash(*id) as usize & n == 0);
                let split = !low.is_empty() && !high.is_empty();
                for (dest, list) in [(slot, low), (slot + n, high)] {
                    let bucket = &mut bins[dest];
                    bucket.ids = list;
                    if bin.tree.is_some() && bucket.ids.len() > 6 {
                        if split {
                            bucket.treeify();
                        } else {
                            bucket.tree = bin.tree.take();
                        }
                    }
                }
            }
        }
    }
    ids.clear();
    ids.extend(bins.into_iter().flat_map(|b| b.ids));
}

// Highly colliding integer keys use a red-black tree. Its topology matters
// because new keys follow their parent in traversal order and the root
// moves to the front after rebalancing. Index zero is the black sentinel.
#[derive(Default)]
struct Link {
    hash: i32,
    entry: i32,
    parent: usize,
    child: [usize; 2],
    red: bool,
}
struct CollisionTree {
    nodes: Vec<Link>,
    root: usize,
}
impl CollisionTree {
    fn new() -> Self {
        Self {
            nodes: vec![Link::default()],
            root: 0,
        }
    }
    fn insert(&mut self, hash: i32, entry: i32) -> i32 {
        let mut parent = 0;
        let mut side = 0;
        let mut at = self.root;
        while at != 0 {
            parent = at;
            // Integer hash spreading is one-to-one for distinct values.
            side = usize::from(hash > self.nodes[parent].hash);
            at = self.nodes[parent].child[side];
        }
        let id = self.nodes.len();
        self.nodes.push(Link {
            hash,
            entry,
            parent,
            red: true,
            child: [0; 2],
        });
        if parent == 0 {
            self.root = id;
        } else {
            self.nodes[parent].child[side] = id;
        }
        self.balance(id);
        self.nodes[parent].entry
    }
    // Promote child[side], moving its inner subtree to the old root.
    fn rotate(&mut self, top: usize, side: usize) {
        let n = &mut self.nodes;
        let next = n[top].child[side];
        let parent = n[top].parent;
        let middle = n[next].child[1 - side];
        n[top].child[side] = middle;
        if middle != 0 {
            n[middle].parent = top;
        }
        n[next].parent = parent;
        if parent == 0 {
            self.root = next;
        } else {
            let index = usize::from(n[parent].child[1] == top);
            n[parent].child[index] = next;
        }
        n[next].child[1 - side] = top;
        n[top].parent = next;
    }
    fn balance(&mut self, mut id: usize) {
        loop {
            let parent = self.nodes[id].parent;
            if !self.nodes[parent].red {
                break;
            }
            let grand = self.nodes[parent].parent;
            let side = usize::from(self.nodes[grand].child[1] == parent);
            let uncle = self.nodes[grand].child[1 - side];
            if self.nodes[uncle].red {
                self.nodes[uncle].red = false;
                self.nodes[parent].red = false;
                self.nodes[grand].red = true;
                id = grand;
                continue;
            }
            let pivot = if self.nodes[parent].child[side] == id {
                parent
            } else {
                self.rotate(parent, 1 - side);
                id
            };
            self.nodes[pivot].red = false;
            self.nodes[grand].red = true;
            self.rotate(grand, side);
            break;
        }
        self.nodes[self.root].red = false;
    }
}
