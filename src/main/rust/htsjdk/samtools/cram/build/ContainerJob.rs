/*
 * The MIT License
 *
 * Copyright (c) 2026 RuHTSJDK contributors
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 * THE SOFTWARE.
 */
//! The work on a container that runs as a job of [`parallelism`]: the conversion of its records,
//! the parts of its compression header, and the encoding and compression of its slices. There is
//! no counterpart in HTSJDK.
//!
//! [`parallelism`]: crate::htsjdk::samtools::util::parallelism
#![allow(non_snake_case)]

use super::{
    super::{
        compression::{CompressionPlan, RAWExternalCompressor},
        encoding::writer::CramRecordWriter,
        r#ref::ReferenceBases,
        structure::{
            block::Block, AlignmentContext, CRAMCompressionRecord as Record,
            CRAMEncodingStrategy as Strategy, CompressorCache, EncodingDescriptor, Slice,
            SliceOutline, SubstitutionMatrix, WriterHeader,
        },
    },
    compression_header_factory::{descriptor, substitution_matrix, tag_codecs, tag_dictionary},
    slice_factory::convert,
};
use crate::htsjdk::samtools::{util::SequenceUtil, PackedRecords, RecordUnpacker, SAMRecord};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, ErrorKind},
    rc::Rc,
    sync::Arc,
};

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}

pub(super) enum Row {
    /// Its contents are somewhere else.
    Absent,
    Packed(usize),
    /// It has a state that `PackedRecords` cannot keep.
    Owned(Box<SAMRecord>),
}

/// Records with the same reference. Between them there are only some without a reference.
pub(super) struct Run {
    /// The number of the first one in the slice.
    pub(super) place: usize,
    pub(super) reference: i32,
    /// How many bases of the reference they need.
    pub(super) need: i64,
    /// What the source has given for them. Another run can have another answer for the same
    /// reference.
    pub(super) sequence: Option<ReferenceBases>,
}

/// The records of a slice before their conversion.
#[derive(Default)]
pub(super) struct RawSlice {
    /// The number of the reference, or one of the special numbers of `ReferenceContext`.
    pub(super) context: i32,
    pub(super) rows: Vec<Row>,
    pub(super) packed: PackedRecords,
    pub(super) runs: Vec<Run>,
    /// If all records have the same reference: the part of it that they cover, and its bases.
    pub(super) alignment: Option<AlignmentContext>,
    pub(super) piece: Option<ReferenceBases>,
    /// Whether there is a record without a reference.
    pub(super) unplaced: bool,
    pub(super) store_nm: bool,
    pub(super) store_md: bool,
}

impl RawSlice {
    /// The reference of all records, if they have the same or none has one.
    pub(super) fn reference(&self) -> Option<i32> {
        let mut references = self.runs.iter().map(|run| run.reference);
        match references.next() {
            None => Some(SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX),
            first if !self.unplaced && references.all(|next| Some(next) == first) => first,
            _ => None,
        }
    }

    pub(super) fn into_records(self) -> impl Iterator<Item = SAMRecord> {
        let mut unpacker = RecordUnpacker::new();
        let packed = self.packed;
        self.rows.into_iter().map(move |row| match row {
            Row::Absent => SAMRecord::new(None),
            Row::Packed(number) => unpacker.unpack_owned(&packed, number),
            Row::Owned(record) => *record,
        })
    }

    fn convert(
        &self,
        groups: &HashMap<String, i32>,
        unpacker: &mut RecordUnpacker,
        output: &mut Vec<Record>,
    ) -> io::Result<()> {
        // The other settings have no influence on a record.
        let mut strategy: Strategy = Strategy::new();
        strategy.setStoreNM(self.store_nm);
        strategy.setStoreMD(self.store_md);
        let mut runs = self.runs.iter().peekable();
        let mut sequence = None;
        for (index, row) in self.rows.iter().enumerate() {
            if let Some(run) = runs.next_if(|run| run.place == index) {
                sequence = run.sequence.as_deref();
            }
            let record = match row {
                Row::Absent => return Err(invalid("a record is missing")),
                Row::Packed(number) => unpacker.unpack(&self.packed, *number),
                Row::Owned(record) => record,
            };
            let reference = record.getReferenceIndex().map_err(invalid)?;
            let placed = reference != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX;
            let bases = sequence.filter(|_| placed);
            output.push(convert(&strategy, groups, record, bases, index as i64)?);
        }
        Ok(())
    }

    /// As `Slice::setReferenceMD5`.
    fn digest(&self, outline: &SliceOutline) -> io::Result<[u8; 16]> {
        let context = outline.alignment.getReferenceContext();
        if !context.isMappedSingleRef() {
            return Ok([0; 16]);
        }
        let asked = self.alignment.as_ref() == Some(&outline.alignment);
        let bases = self.piece.as_ref().filter(|_| asked);
        let bases = bases.ok_or_else(|| invalid("the pool has asked for another piece"))?;
        let span = outline.alignment.getAlignmentSpan();
        SequenceUtil::calculateMD5(bases, 0, span).map_err(invalid)
    }
}

/// What is the same for all containers of a writer.
pub(super) struct Common {
    pub(super) header: WriterHeader,
    pub(super) groups: Arc<HashMap<String, i32>>,
}

/// What a job computes for each external block, by its content ID.
pub(super) type Plans = BTreeMap<i32, CompressionPlan>;

// Equivalence: EQH-CRAM-POOL
pub(super) struct ContainerJob {
    pub(super) common: Arc<Common>,
    pub(super) slices: Vec<RawSlice>,
    /// Without the tags that no container before had.
    pub(super) plans: Plans,
    pub(super) gzip_level: i32,
    #[cfg(test)]
    pub(super) give_back: bool,
}

/// A container without what depends on the containers before it.
pub(super) struct EncodedContainer {
    pub(super) dictionary: Vec<Vec<Vec<u8>>>,
    pub(super) tags: Vec<(i32, EncodingDescriptor)>,
    pub(super) matrix: SubstitutionMatrix,
    pub(super) slices: Vec<EncodedSlice>,
    /// Complete.
    pub(super) plans: Plans,
}
pub(super) struct EncodedSlice {
    pub(super) outline: SliceOutline,
    pub(super) core: Block,
    pub(super) external: BTreeMap<i32, EncodedBlock>,
}
/// The results of the codecs of the plan.
pub(super) struct EncodedBlock {
    pub(super) raw_length: i32,
    pub(super) results: Vec<Vec<u8>>,
}

impl ContainerJob {
    /// The records come back. There is no container if the caller has to make it, because of an
    /// error or of a record that a later step can refuse. Otherwise the packed records are gone.
    /// The caller has allocated the others one by one and waits less if it frees them itself.
    pub(super) fn run(self) -> (Vec<RawSlice>, Option<EncodedContainer>) {
        let Self {
            common,
            mut slices,
            plans,
            gzip_level,
            ..
        } = self;
        let container = encode(&common, &slices, plans, gzip_level);
        let container = container.ok().flatten();
        #[cfg(test)]
        let container = container.filter(|_| !self.give_back);
        if container.is_some() {
            for slice in &mut slices {
                slice.packed = PackedRecords::default();
                slice.runs.clear();
                slice.piece = None;
            }
        }
        (slices, container)
    }
}

fn encode(
    common: &Common,
    raw: &[RawSlice],
    mut plans: Plans,
    gzip_level: i32,
) -> io::Result<Option<EncodedContainer>> {
    let mut records = Vec::with_capacity(raw.iter().map(|slice| slice.rows.len()).sum());
    let mut unpacker = RecordUnpacker::new();
    for slice in raw {
        slice.convert(&common.groups, &mut unpacker, &mut records)?;
    }
    drop(unpacker);
    if !records.iter().all(Record::encodable) {
        return Ok(None);
    }
    let (dictionary, ids) = tag_dictionary(&mut records)?;
    let mut header = common.header.toHeader();
    let mut tags = Vec::with_capacity(ids.len());
    let mut scratch = Vec::new();
    for id in ids {
        let descriptor = descriptor(&records, id, &mut scratch)?;
        // The caller compresses the streams, so the writer needs no compressor for them.
        header.addTagEncoding(
            id,
            Rc::new(RAWExternalCompressor::new()),
            descriptor.clone(),
        )?;
        tags.push((id, descriptor));
        plans.entry(id).or_insert_with(|| CompressionPlan {
            first: 0,
            codecs: tag_codecs(id, gzip_level),
        });
    }
    let matrix = substitution_matrix(&mut records)?;
    header.setSubstitutionMatrix(matrix.clone());
    // A codec keeps nothing from one block to the next but its buffers.
    let mut cache = CompressorCache::new();
    let mut slices = Vec::with_capacity(raw.len());
    let mut rest = records.as_mut_slice();
    for slice in raw {
        let (records, after) = rest.split_at_mut(slice.rows.len());
        rest = after;
        let mut outline = SliceOutline::of(records)?;
        outline.md5 = slice.digest(&outline)?;
        let model = Slice::prepare(records);
        let writer = CramRecordWriter::new(&header, outline.alignment.getReferenceContext())?;
        let start = outline.alignment.getAlignmentStart();
        let (core, streams) = writer.into_streams(records, start)?;
        let mut external = BTreeMap::new();
        for (id, data) in streams.into_iter().filter(|(_, data)| !data.is_empty()) {
            let plan = plans.get(&id);
            let plan = plan.ok_or_else(|| invalid("a stream without a plan"))?;
            let mut results = Vec::with_capacity(plan.codecs.len());
            for &(method, arg) in &plan.codecs {
                let codec = cache.getCompressorForMethod(method, arg)?;
                results.push(codec.compress(&data, Some(&model))?.into_owned());
            }
            let raw_length = data.len() as i32;
            external.insert(
                id,
                EncodedBlock {
                    raw_length,
                    results,
                },
            );
        }
        slices.push(EncodedSlice {
            outline,
            core,
            external,
        });
    }
    Ok(Some(EncodedContainer {
        dictionary,
        tags,
        matrix,
        slices,
        plans,
    }))
}
