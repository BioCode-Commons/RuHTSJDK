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
//! Makes containers with jobs of [`parallelism`] and gives them back in order. There is no
//! counterpart in HTSJDK.
//!
//! The jobs get only records of which every step of `ContainerFactory` is known to succeed. All
//! others go through the factory itself, so that its errors come with the same record as without
//! a pool.
//!
//! [`parallelism`]: crate::htsjdk::samtools::util::parallelism
#![allow(non_snake_case)]

use super::{
    super::{
        compression::BZIP2ExternalCompressor,
        r#ref::ReferenceContext as Context,
        structure::{AlignmentContext, Container, ReadTag},
    },
    container_job::{Common, ContainerJob, EncodedContainer, RawSlice, Row, Run},
    slice_factory::Asked,
    ContainerFactory,
};
use crate::htsjdk::samtools::{
    util::{
        heap_limit,
        held_messages::{self, HeldMessage},
        parallelism::{self, Ordered},
    },
    CigarOperator as Op, PackedCigar, SAMRecord, SAMTag, SAMTagValue as Value,
    ValidationStringency,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    io,
    rc::Rc,
    sync::Arc,
};

/// A record on its way to a container.
// A box would cost an allocation for each record.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Incoming {
    Owned(SAMRecord),
    /// The caller can change it until its slice is complete.
    Shared(Rc<RefCell<SAMRecord>>),
}
impl Incoming {
    pub(crate) fn into_shared(self) -> Rc<RefCell<SAMRecord>> {
        match self {
            Self::Owned(record) => Rc::new(RefCell::new(record)),
            Self::Shared(record) => record,
        }
    }
    fn copy(&self) -> SAMRecord {
        match self {
            Self::Owned(record) => record.clone(),
            Self::Shared(record) => record.borrow().clone(),
        }
    }
}

/// What the pool has done with a record.
pub(crate) enum Added {
    Done,
    /// The factory has to take over the records of the container.
    HandOver,
    /// The same, and this record is not among them yet.
    HandOverBefore(Box<Incoming>),
}

/// What a test decides in place of the clock.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Habits {
    /// Write each container at once, or only when there are too many of them.
    pub(crate) early: Option<bool>,
    /// The factory makes every container whose number has this divisor.
    pub(crate) give_back: Option<usize>,
    /// The limit for copies of sequences
    pub(crate) copies: Option<usize>,
}

/// A container in flight.
struct InFlight {
    slices: usize,
    asked: Asked,
    /// What the source has printed because of `asked`. Without a pool it would be asked when the
    /// containers before this one have been written.
    messages: Vec<HeldMessage>,
    /// The addresses and the sizes of the sequences and pieces that it keeps.
    sequences: BTreeMap<usize, usize>,
    /// The record behind it.
    next: Option<SAMRecord>,
}

pub(crate) struct ContainerPool {
    common: Arc<Common>,
    indexed: bool,
    /// The factory collects the records of the container, as without a pool.
    pub(crate) in_factory: bool,
    /// As in the factory.
    current: i32,
    bases: i64,
    pending: Pending,
    /// The complete slices of the container.
    staged: Vec<RawSlice>,
    /// The requests for them, and their messages.
    asked: Option<Asked>,
    messages: Vec<HeldMessage>,
    jobs: Ordered<(Vec<RawSlice>, Option<EncodedContainer>)>,
    in_flight: VecDeque<InFlight>,
    /// The bytes that only containers in flight need.
    old_sequences: usize,
    /// The highest reference so far.
    last_reference: i32,
    #[cfg(test)]
    pub(crate) habits: Habits,
    #[cfg(test)]
    submitted: usize,
}

/// A record that is not in its row yet, because the caller can change it.
struct Shared {
    place: usize,
    reference: i32,
    record: Rc<RefCell<SAMRecord>>,
}

/// The records of the slice that is not complete.
#[derive(Default)]
struct Pending {
    slice: RawSlice,
    shared: Vec<Shared>,
    /// The references of all runs but the last, and the length of their sequences.
    other_references: BTreeSet<i32>,
    other_sequences: i64,
    /// The first and the last base of the placed records.
    extent: Option<(i32, i32)>,
}

impl Pending {
    /// The jobs can keep this much of what a source would not keep itself.
    const MAX_COPIES: usize = 64 << 20;
    /// The linear index of a BAI file ends there.
    const MAX_POSITION: i64 = 1 << 29;

    /// A record of this reference comes next. False if it would keep too much in memory, or if
    /// there is no such reference.
    fn begin_record<M>(&mut self, factory: &ContainerFactory<'_, M>, reference: i32) -> bool {
        let last = self.slice.runs.last().map(|run| run.reference);
        if reference == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX || last == Some(reference) {
            return true;
        }
        let new = last.filter(|&last| self.other_references.insert(last));
        let length = new.and_then(|last| factory.sequence_length(last));
        self.other_sequences += i64::from(length.unwrap_or(0));
        self.slice.runs.push(Run {
            place: self.slice.rows.len(),
            reference,
            need: 0,
            sequence: None,
        });
        // `ReferenceSource` keeps contigs up to this size for the next slice.
        let limit = heap_limit::for_reuse().max(Self::MAX_COPIES as u64);
        factory.sequence_length(reference).is_some() && self.other_sequences as u64 <= limit
    }

    /// Find the part of the reference that the slice covers. False if it has no bases.
    fn align(&mut self, reference: Option<i32>) -> bool {
        let Some((start, end)) = self.extent else {
            return true;
        };
        let context = reference.and_then(|reference| Context::new(reference).ok());
        self.slice.alignment =
            context.map(|context| AlignmentContext::new(context, start, end - start + 1));
        end >= start
    }

    // Equivalence: EQH-CRAM-POOL
    /// Add the contents of a record. False if the factory has to convert this slice.
    fn fill(
        &mut self,
        record: SAMRecord,
        place: Option<usize>,
        groups: &HashMap<String, i32>,
    ) -> bool {
        let silent = record.getValidationStringency() == ValidationStringency::SILENT;
        // The factory gets a refused record and has to find its error, or to print it. So nothing
        // here may call a getter that reports it only once. A shared record is a copy, and the
        // factory would print the message of the original again.
        let untouched = silent && record.hasVariableBytes();
        let valid = untouched || (!record.hasPendingError() && record.getCigar().is_ok());
        let slice = &mut self.slice;
        let (row, extent) = if valid && slice.packed.push(&record) {
            slice.packed.silence_last();
            let parts = slice.packed.last_parts();
            let extent = parts.and_then(|parts| {
                let tags = plain_tags(parts.tags, groups);
                let bases = parts.bases.iter().all(|&b| b < 127);
                let fields = Fields {
                    record: &record,
                    name: parts.name,
                    read_length: parts.read_length,
                    qualities: parts.qualities,
                };
                let extent = match parts.cigar {
                    PackedCigar::Words(words) => fields.extent(words_of(words)),
                    PackedCigar::Elements(elements) => {
                        let elements = elements.iter();
                        let elements = elements.map(|e| (Some(e.getOperator()), e.getLength()));
                        fields.extent(elements)
                    }
                };
                extent.filter(|_| tags && bases)
            });
            (Row::Packed(slice.packed.len() - 1), extent)
        } else {
            let extent = if valid {
                owned_extent(&record, groups)
            } else {
                None
            };
            (Row::Owned(Box::new(record)), extent)
        };
        match place {
            Some(place) => slice.rows[place] = row,
            None => slice.rows.push(row),
        }
        match extent {
            None => false,
            Some(None) => {
                slice.unplaced = true;
                true
            }
            Some(Some(Extent { start, end, need })) => {
                let (first, last) = self.extent.unwrap_or((start, end));
                self.extent = Some((first.min(start), last.max(end)));
                let runs = &mut slice.runs;
                let after = place.map_or(runs.len(), |place| {
                    runs.partition_point(|run| run.place <= place)
                });
                let run = &mut runs[after - 1];
                run.need = run.need.max(need);
                need <= Self::MAX_POSITION
            }
        }
    }
}

fn words_of(bytes: &[u8]) -> impl Iterator<Item = (Option<Op>, i32)> + '_ {
    bytes.as_chunks::<4>().0.iter().map(|&word| {
        let word = u32::from_le_bytes(word);
        let op = Op::values().get(word as usize & 15).copied();
        (op, (word >> 4) as i32)
    })
}

/// Where a placed record is.
struct Extent {
    /// Its first and its last base in a CRAM slice.
    start: i32,
    end: i32,
    /// How many bases its reference must have.
    need: i64,
}

struct Fields<'a> {
    record: &'a SAMRecord,
    name: &'a [u8],
    read_length: usize,
    /// None if they are missing.
    qualities: Option<&'a [u8]>,
}
impl Fields<'_> {
    // Equivalence: EQH-CRAM-POOL
    /// None if one of these fields can make a step of the factory fail. False alarms are allowed.
    /// The inner one is None for a record without a reference.
    fn extent(&self, cigar: impl Iterator<Item = (Option<Op>, i32)>) -> Option<Option<Extent>> {
        let name = (1..=254).contains(&self.name.len());
        if !name || !self.name.iter().all(|b| (b'!'..=b'~').contains(b)) {
            return None;
        }
        if let Some(qualities) = self.qualities {
            if qualities.len() != self.read_length || !qualities.iter().all(|&q| q <= 93) {
                return None;
            }
        }
        let unmapped = self.record.getReadUnmappedFlag();
        let start = self.record.getAlignmentStart();
        let reference = self.record.getReferenceIndex().ok()?;
        if reference == SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            return (unmapped && start == SAMRecord::NO_ALIGNMENT_START).then_some(None);
        }
        if start < 1 {
            return None;
        }
        let read_length = self.read_length as i64;
        if unmapped {
            let (end, need) = (0, i64::from(start) + read_length);
            return Some(Some(Extent { start, end, need }));
        }
        // The CRAM record has no end, only features and a read length, from which others compute it.
        let (mut read, mut aligned, mut end) = (0i64, 0i64, i64::from(start) - 1 + read_length);
        for (op, count) in cigar {
            let (op, count) = (op?, i64::from(count));
            if count == 0 {
                return None;
            }
            if op.consumesReadBases() {
                read += count;
            }
            if op.consumesReferenceBases() {
                aligned += count;
            }
            match op {
                Op::I | Op::S => end -= count,
                Op::D | Op::N => end += count,
                _ => (),
            }
        }
        let need = i64::from(start) - 1 + aligned;
        let whole = read == read_length || read_length == 0;
        let end = i32::try_from(end)
            .ok()
            .filter(|&end| whole && end >= start)?;
        Some(Some(Extent { start, end, need }))
    }
}

/// `Fields::extent` and the tags for a record that cannot be packed.
fn owned_extent(record: &SAMRecord, groups: &HashMap<String, i32>) -> Option<Option<Extent>> {
    // The getters below would report this error.
    if record.hasPendingError() {
        return None;
    }
    let bases = record.tryGetReadBases().ok()??;
    let qualities = record.tryGetBaseQualities().ok()??;
    let fields = Fields {
        record,
        name: record.getReadName()?.as_bytes(),
        read_length: usize::try_from(record.getReadLength()).ok()?,
        qualities: (!record.isNullQualitiesSentinel()).then_some(qualities),
    };
    if bases.len() != fields.read_length || !bases.iter().all(|&b| b < 127) {
        return None;
    }
    record.getMateReferenceIndex().ok()?;
    let nodes = record.tryGetBinaryAttributes().ok()?;
    for node in nodes.into_iter().flat_map(|head| head.iter()) {
        let (key, value) = (SAMTag::makeStringTag(node.tag()).ok()?, node.value());
        let number = matches!(value, Value::Byte(_) | Value::Short(_) | Value::Integer(_));
        let valid = match (key, value) {
            ("RG", Value::String(id)) => groups.contains_key(id.as_str()),
            ("RG", _) => false,
            ("NM", _) => number,
            _ => true,
        };
        let tag = ReadTag::from_attribute(key, value.clone());
        if !valid || !tag.is_ok_and(|tag| tag.encodable()) {
            return None;
        }
    }
    let cigar = record.getCigar().ok()?.getCigarElements().iter();
    fields.extent(cigar.map(|e| (Some(e.getOperator()), e.getLength())))
}

// Equivalence: EQH-CRAM-POOL
/// Whether all tags are complete and of the usual kinds, with values that CRAM can store.
fn plain_tags(mut tags: &[u8], groups: &HashMap<String, i32>) -> bool {
    const LIMIT: usize = 1 << 20;
    while let Some((&[first, second, kind], rest)) = tags.split_first_chunk() {
        if !first.is_ascii_alphabetic() || !second.is_ascii_alphanumeric() {
            return false;
        }
        let size = match kind {
            b'A' => usize::from(rest.first().is_some_and(u8::is_ascii_graphic)),
            b'c' | b'C' => 1,
            b's' | b'S' => 2,
            b'i' | b'I' | b'f' => 4,
            b'Z' => match rest.iter().position(|&b| b == 0) {
                Some(end) if end < LIMIT && rest[..end].is_ascii() => end + 1,
                _ => 0,
            },
            b'B' => match rest.split_first_chunk() {
                Some((&[kind, a, b, c, d], _)) => {
                    let width = match kind {
                        b'c' | b'C' => 1,
                        b's' | b'S' => 2,
                        b'i' | b'I' | b'f' => 4,
                        _ => 0,
                    };
                    let count = u32::from_le_bytes([a, b, c, d]) as usize;
                    if width > 0 && count < LIMIT {
                        5 + count * width
                    } else {
                        0
                    }
                }
                None => 0,
            },
            _ => 0,
        };
        if size == 0 || size > rest.len() {
            return false;
        }
        let (value, after) = rest.split_at(size);
        let valid = match [first, second] {
            // A long CIGAR is moved out of its tag.
            [b'C', b'G'] => false,
            [b'N', b'M'] => matches!(kind, b'c' | b'C' | b's' | b'S' | b'i' | b'I'),
            [b'R', b'G'] => {
                let id = value.strip_suffix(b"\0").filter(|_| kind == b'Z');
                let id = id.and_then(|id| std::str::from_utf8(id).ok());
                id.is_some_and(|id| groups.contains_key(id))
            }
            _ => true,
        };
        if !valid {
            return false;
        }
        tags = after;
    }
    tags.is_empty()
}

/// The size of the sequences that only containers before the newest one keep. The newest one needs
/// its sequences without a pool, too. In name order these can be all sequences of a genome.
pub(crate) fn old_sequences<'a>(
    containers: impl DoubleEndedIterator<Item = &'a BTreeMap<usize, usize>>,
) -> usize {
    let mut containers = containers.rev();
    let newest = containers.next();
    let older = containers.flatten();
    let older = older.filter(|(bases, _)| newest.is_some_and(|c| !c.contains_key(bases)));
    older.collect::<BTreeMap<_, _>>().into_values().sum()
}

impl ContainerPool {
    /// Containers in flight can keep about one large sequence besides those of the newest one.
    const MAX_OLD_SEQUENCES: usize = 256 << 20;

    /// None if one thread is enough, or if a compressor depends on more than its data.
    pub(crate) fn new(factory: &ContainerFactory<'_>, indexed: bool) -> Option<Self> {
        if parallelism::threads() < 2 || factory.compression.plans(0).is_none() {
            return None;
        }
        Some(Self {
            common: Arc::new(factory.common()),
            indexed,
            in_factory: false,
            current: Context::UNINITIALIZED_REFERENCE_ID,
            bases: 0,
            pending: Pending::default(),
            staged: Vec::new(),
            asked: None,
            messages: Vec::new(),
            jobs: Ordered::for_long_jobs(),
            in_flight: VecDeque::new(),
            old_sequences: 0,
            last_reference: 0,
            #[cfg(test)]
            habits: Habits::default(),
            #[cfg(test)]
            submitted: 0,
        })
    }

    // Equivalence: EQH-CRAM-POOL
    /// `ContainerFactory::getNextContainer`, but a container that is complete goes to a job.
    pub(crate) fn add<M>(
        &mut self,
        factory: &mut ContainerFactory<'_, M>,
        mut record: Incoming,
    ) -> Added {
        // Every error comes again from the factory.
        let arrival = match &mut record {
            Incoming::Owned(record) => factory.arrive(record).ok(),
            Incoming::Shared(record) => match record.try_borrow_mut() {
                Ok(mut record) => factory.arrive(&mut record).ok(),
                Err(_) => None,
            },
        };
        let updated = arrival.and_then(|(reference, length)| {
            let count = self.pending.slice.rows.len() as i32;
            let first = self.staged.is_empty();
            let slices = &factory.slices;
            let context = slices.update(self.current, reference, count, self.bases, first);
            Some((reference, length, context.ok()?))
        });
        let Some((reference, length, context)) = updated else {
            return Added::HandOverBefore(Box::new(record));
        };
        if context == Context::UNINITIALIZED_REFERENCE_ID {
            if !self.close_slice(factory) {
                return Added::HandOverBefore(Box::new(record));
            }
            let slices = self.staged.len() as i32;
            if factory.shouldEmitContainer(self.current, reference, slices)
                && !self.submit(factory, Some(record.copy()))
            {
                return Added::HandOverBefore(Box::new(record));
            }
            self.bases = 0;
            self.current = reference;
        } else {
            self.current = context;
        }
        self.bases = self.bases.wrapping_add(i64::from(length));
        if self.admit(factory, record, reference) {
            Added::Done
        } else {
            Added::HandOver
        }
    }

    /// Add a record to the slice. False if the factory has to convert it.
    fn admit<M>(
        &mut self,
        factory: &ContainerFactory<'_, M>,
        record: Incoming,
        reference: i32,
    ) -> bool {
        let small = self.pending.begin_record(factory, reference);
        // An index refuses a reference before the last one.
        let placed = reference != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX;
        let ordered = !self.indexed || !placed || reference >= self.last_reference;
        self.last_reference = self.last_reference.max(reference);
        let accepted = match record {
            Incoming::Owned(record) => self.pending.fill(record, None, &self.common.groups),
            Incoming::Shared(record) => {
                let rows = &mut self.pending.slice.rows;
                self.pending.shared.push(Shared {
                    place: rows.len(),
                    reference,
                    record,
                });
                rows.push(Row::Absent);
                true
            }
        };
        small && ordered && accepted
    }

    /// `ContainerFactory::getNextContainer` while the factory collects the records.
    pub(crate) fn pass<M>(
        &mut self,
        factory: &mut ContainerFactory<'_, M>,
        record: Incoming,
        offset: i64,
    ) -> io::Result<Option<Container>> {
        let record = record.into_shared();
        if let Ok(record) = record.try_borrow() {
            let reference = record.getReferenceIndex().unwrap_or(-1);
            self.last_reference = self.last_reference.max(reference);
        }
        factory.getNextContainer(record, offset)
    }

    // Equivalence: EQH-CRAM-POOL
    /// Complete the slice, and make the requests of `SliceStaging::add_entry` for its records. No
    /// step before a request can fail any more. False if the factory has to convert the records.
    fn close_slice<M>(&mut self, factory: &mut ContainerFactory<'_, M>) -> bool {
        let shared = std::mem::take(&mut self.pending.shared);
        let accepted = shared.iter().all(|row| {
            let record = row.record.try_borrow().map(|record| record.clone());
            record.is_ok_and(|record| {
                record.getReferenceIndex().ok() == Some(row.reference)
                    && self
                        .pending
                        .fill(record, Some(row.place), &self.common.groups)
            })
        });
        let reference = self.pending.slice.reference();
        // The slices of a container must agree about this.
        let first = self.staged.first();
        let agree = first.is_none_or(|first| first.reference() == reference);
        if !accepted || !agree || !self.pending.align(reference) || !self.ask_sequences(factory) {
            // The caller still has these records.
            self.pending.shared = shared;
            return false;
        }
        let mut slice = std::mem::take(&mut self.pending).slice;
        slice.context = self.current;
        slice.store_nm = factory.getEncodingStrategy().getStoreNM();
        slice.store_md = factory.getEncodingStrategy().getStoreMD();
        self.staged.push(slice);
        true
    }

    fn ask_sequences<M>(&mut self, factory: &mut ContainerFactory<'_, M>) -> bool {
        let slices = &mut factory.slices;
        let asked = self.asked.get_or_insert_with(|| slices.begin_requests());
        let mut runs = self.pending.slice.runs.iter_mut();
        // A source can give another copy of a sequence for each run.
        let mut seen: HashMap<i32, Vec<usize>> = HashMap::new();
        let mut copies = 0;
        let limit = Pending::MAX_COPIES;
        #[cfg(test)]
        let limit = self.habits.copies.unwrap_or(limit);
        let (complete, mut messages) = held_messages::apart(|| {
            runs.all(|run| {
                run.sequence = slices.sequence(run.reference, asked);
                let Some(sequence) = &run.sequence else {
                    return false;
                };
                let (known, address) = (
                    seen.entry(run.reference).or_default(),
                    Arc::as_ptr(sequence.array()) as usize,
                );
                if !known.contains(&address) {
                    copies += if known.is_empty() { 0 } else { sequence.len() };
                    known.push(address);
                }
                copies <= limit && run.need <= sequence.len() as i64
            })
        });
        self.messages.append(&mut messages);
        complete
    }

    // Equivalence: EQH-CRAM-POOL
    /// Make the requests of `SliceStaging::slices` and give the container to a job. False if the
    /// factory has to make it. Then its last slice is not complete again.
    fn submit<M>(
        &mut self,
        factory: &mut ContainerFactory<'_, M>,
        next: Option<SAMRecord>,
    ) -> bool {
        let asked = self.asked.as_mut().expect("each slice has asked");
        let (complete, mut messages) = held_messages::apart(|| {
            self.staged.iter_mut().all(|slice| {
                let Some(alignment) = &slice.alignment else {
                    return true;
                };
                slice.piece = factory.slices.piece(alignment, asked);
                slice.piece.is_some()
            })
        });
        self.messages.append(&mut messages);
        if !complete {
            self.pending.slice = self.staged.pop().expect("it has a slice");
            return false;
        }
        let slices = std::mem::take(&mut self.staged);
        let sequences = slices.iter().flat_map(|slice| {
            let sequences = slice.runs.iter().filter_map(|run| run.sequence.as_ref());
            sequences.chain(&slice.piece)
        });
        let sequences = sequences.map(|bases| {
            let array = bases.array();
            (Arc::as_ptr(array) as usize, array.len())
        });
        self.in_flight.push_back(InFlight {
            slices: slices.len(),
            sequences: sequences.collect(),
            asked: self.asked.take().expect("each slice has asked"),
            messages: std::mem::take(&mut self.messages),
            next,
        });
        self.count_old_sequences();
        // Each of these slices can use up one block of the span of a trial.
        let ahead: usize = self.in_flight.iter().map(|c| c.slices).sum();
        let plans = factory.compression.plans(ahead as i32);
        let job = ContainerJob {
            common: self.common.clone(),
            slices,
            plans: plans.expect("the compressors have been asked before"),
            gzip_level: factory.getEncodingStrategy().getGZIPCompressionLevel(),
            #[cfg(test)]
            give_back: {
                self.submitted += 1;
                let divisor = self.habits.give_back;
                divisor.is_some_and(|n| self.submitted.is_multiple_of(n))
            },
        };
        self.jobs
            .submit(BZIP2ExternalCompressor::inherit(|| job.run()));
        true
    }

    fn count_old_sequences(&mut self) {
        let containers = self.in_flight.iter().map(|c| &c.sequences);
        self.old_sequences = old_sequences(containers);
    }

    /// Submit what is left at the end. False if the factory has to make the last container.
    pub(crate) fn finish<M>(&mut self, factory: &mut ContainerFactory<'_, M>) -> bool {
        if !self.pending.slice.rows.is_empty() && !self.close_slice(factory) {
            return false;
        }
        if !self.staged.is_empty() && !self.submit(factory, None) {
            return false;
        }
        factory.resume(Vec::new(), Context::UNINITIALIZED_REFERENCE_ID, self.bases);
        true
    }

    /// Whether the oldest container in flight should be written, or one of them if `all`.
    pub(crate) fn has_container(&self, all: bool) -> bool {
        let full = self.jobs.is_full() || self.old_sequences > Self::MAX_OLD_SEQUENCES;
        let ready = self.jobs.is_ready();
        #[cfg(test)]
        let ready = self.habits.early.unwrap_or(ready);
        !self.jobs.is_empty() && (all || full || ready)
    }

    // Equivalence: EQH-CRAM-POOL
    /// Wait for the oldest container in flight, which begins at this offset. With it comes the
    /// record behind it. After an error the factory has the state that it has without a pool.
    pub(crate) fn take<M>(
        &mut self,
        factory: &mut ContainerFactory<'_, M>,
        offset: i64,
    ) -> io::Result<(Container, Option<SAMRecord>)> {
        self.print_messages();
        let container = self.in_flight.pop_front();
        let InFlight { asked, next, .. } = container.expect("the caller has asked for it");
        self.count_old_sequences();
        let container = match self.jobs.take().expect("each container has a job") {
            (_, Some(encoded)) => factory.assemble(encoded, offset)?,
            (slices, None) => {
                let ahead = factory.slices.repeat(asked);
                factory.stage(slices)?;
                let container = factory.make_container(offset)?;
                factory.slices.go_on(ahead);
                container
            }
        };
        Ok((container, next))
    }

    // Equivalence: EQH-CRAM-POOL
    /// Print what the source has said about the oldest container that has not been written. What
    /// it has said about those behind it waits, as one can fail to be written.
    pub(crate) fn print_messages(&mut self) {
        let oldest = self.in_flight.front_mut().map(|c| &mut c.messages);
        held_messages::release(std::mem::take(oldest.unwrap_or(&mut self.messages)));
    }

    /// The factory gets the records of the container that is not complete, and all that come
    /// until it is. Those before it have been written.
    pub(crate) fn hand_over<M>(&mut self, factory: &mut ContainerFactory<'_, M>) -> io::Result<()> {
        self.in_factory = true;
        if let Some(asked) = self.asked.take() {
            factory.slices.repeat(asked);
        }
        factory.stage(std::mem::take(&mut self.staged))?;
        let Pending { slice, shared, .. } = std::mem::take(&mut self.pending);
        let records = slice.into_records().map(RefCell::new).map(Rc::new);
        let mut records: Vec<_> = records.collect();
        for row in shared {
            records[row.place] = row.record;
        }
        factory.resume(records, self.current, self.bases);
        Ok(())
    }

    /// Go on after the factory has made a container. If the source has given pieces for it, the
    /// factory makes the next one, too.
    pub(crate) fn take_over<M>(&mut self, factory: &mut ContainerFactory<'_, M>) -> io::Result<()> {
        if factory.slices.pieces {
            return Ok(());
        }
        let (records, current, bases) = factory.suspend();
        self.in_factory = false;
        self.current = current;
        self.bases = bases;
        let mut accepted = true;
        for record in records {
            let record = match Rc::try_unwrap(record) {
                Ok(record) => Incoming::Owned(record.into_inner()),
                Err(record) => Incoming::Shared(record),
            };
            // This is the first record of its container.
            accepted &= self.admit(factory, record, current);
        }
        if accepted {
            Ok(())
        } else {
            self.hand_over(factory)
        }
    }
}
