/*
 * The MIT License
 *
 * Copyright (c) 2015 Tim Fennell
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

//! Sample one decision per read name in batches of novel templates.
//! Reproduce the traversal order of a Java String HashSet before applying
//! Collections.shuffle, since both affect which templates a seed selects.
#![allow(non_snake_case)]

use super::{
    downsampling_iterator::{illegal_argument, read_name, unsupported_remove, Counts},
    util::{fast_hash::FastHashMap, CloseableIterator, IteratorError},
    ConstantMemoryDownsamplingIterator, DownsamplingIterator, PackedRecords, RecordUnpacker,
    SAMException, SAMRecord, ValidationStringency,
};
use java_behavior::hash_map::JavaHashMap;
use std::borrow::Borrow;

enum Input<I: Iterator> {
    Direct(I),
    Chained(ConstantMemoryDownsamplingIterator<I>),
}

// Equivalence: EQH-PACKED-CHUNK
/// Where the iterator keeps the records of a chunk until it returns them.
pub trait RecordChunk<T>: Default {
    fn push(&mut self, record: T);
    /// The record with this number. Every record is taken at most once.
    fn take(&mut self, number: usize) -> T;
    fn clear(&mut self);
}
impl<T> RecordChunk<T> for Vec<Option<T>> {
    fn push(&mut self, record: T) {
        self.push(Some(record));
    }
    fn take(&mut self, number: usize) -> T {
        self[number].take().expect("a record is taken once")
    }
    fn clear(&mut self) {
        self.clear();
    }
}

// Equivalence: EQH-PACKED-CHUNK
/// The contents of the records in a few pieces of memory. Most records are discarded, so it is
/// not worth keeping the allocations of each of them.
#[derive(Default)]
pub struct PackedChunk {
    packed: PackedRecords,
    unpacker: RecordUnpacker,
    /// The records that are not packed.
    whole: Vec<Option<SAMRecord>>,
    /// Where each record is: whether it is packed, and its number there.
    places: Vec<(bool, usize)>,
}
impl RecordChunk<SAMRecord> for PackedChunk {
    fn push(&mut self, record: SAMRecord) {
        // An unpacked record would repeat the warnings of its getters.
        let warns = record.getValidationStringency() == ValidationStringency::LENIENT;
        if !warns && self.packed.push(&record) {
            self.places.push((true, self.packed.len() - 1));
        } else {
            self.places.push((false, self.whole.len()));
            self.whole.push(Some(record));
        }
    }
    fn take(&mut self, number: usize) -> SAMRecord {
        match self.places[number] {
            (true, place) => self.unpacker.unpack_owned(&self.packed, place),
            (false, place) => self.whole.take(place),
        }
    }
    fn clear(&mut self) {
        self.packed.clear();
        self.whole.clear();
        self.places.clear();
    }
}

pub struct HighAccuracyDownsamplingIterator<
    I: Iterator,
    C: RecordChunk<<I as Iterator>::Item> = Vec<Option<<I as Iterator>::Item>>,
> {
    source: Input<I>,
    random: Shuffle,
    counts: Counts,
    target_accuracy: f64,
    total_templates: i64,
    kept_templates: i64,
    decisions: Decisions,
    /// The records of this chunk, and the place of the decision about each.
    records: C,
    places: Vec<usize>,
    /// The number of the next record in the chunk.
    cursor: usize,
    ready: Option<Result<I::Item, SAMException>>,
}

impl<I> HighAccuracyDownsamplingIterator<I>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
{
    pub fn new(source: I, proportion: f64, seed: i32) -> Result<Self, SAMException> {
        Self::from_input(Input::Direct(source), proportion, seed)
    }
    pub(super) fn chained(
        source: ConstantMemoryDownsamplingIterator<I>,
        proportion: f64,
        seed: i32,
    ) -> Result<Self, SAMException> {
        let discarded = source.getDiscardedCount();
        let mut cursor = Self::from_input(Input::Chained(source), proportion, seed)?;
        cursor.counts.recordDiscardRecords(discarded);
        Ok(cursor)
    }
}
impl<I, C> HighAccuracyDownsamplingIterator<I, C>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
    C: RecordChunk<I::Item>,
{
    /// `new` with another place for the records.
    pub(super) fn with_chunk(source: I, proportion: f64, seed: i32) -> Result<Self, SAMException> {
        Self::from_input(Input::Direct(source), proportion, seed)
    }
    fn from_input(source: Input<I>, proportion: f64, seed: i32) -> Result<Self, SAMException> {
        Ok(Self {
            source,
            random: Shuffle::new(seed),
            counts: Counts::new(proportion)?,
            target_accuracy: 0.0001,
            total_templates: 0,
            kept_templates: 0,
            decisions: Decisions::default(),
            records: C::default(),
            places: Vec::new(),
            cursor: 0,
            ready: None,
        })
    }
    pub fn setTargetAccuracy(&mut self, accuracy: f64) -> Result<&mut Self, SAMException> {
        if accuracy >= 1.0 || accuracy <= 1.0 / f64::from(i32::MAX) {
            return Err(illegal_argument(
                "Illegal value. Must be 1/MAX_INT < accuracy < 1",
            ));
        }
        self.target_accuracy = accuracy;
        Ok(self)
    }

    fn calculateTemplatesToKeep(&self, templates: i32, proportion: f64) -> i32 {
        let raw = f64::from(templates) * proportion;
        if self.kept_templates as f64 / (self.total_templates as f64) < proportion {
            raw.ceil() as i32
        } else {
            raw.floor() as i32
        }
    }

    // Equivalence: EQH-PACKED-CHUNK
    fn bufferNextChunkOfRecords(&mut self) -> Result<bool, SAMException> {
        let limit = (1.0 / self.target_accuracy).ceil() as i32;
        self.records.clear();
        self.places.clear();
        self.cursor = 0;
        // The new names of the chunk, one after the other, and where each ends.
        let mut text = String::new();
        let mut new_names = Vec::new();
        if let Input::Chained(first) = &mut self.source {
            first.resetStatistics();
        }
        while new_names.len() < (limit as usize) {
            let next = match &mut self.source {
                Input::Direct(input) => Ok(input.next()),
                Input::Chained(input) => input.next().transpose(),
            };
            let named = next.and_then(|next| {
                if let Some(item) = &next {
                    read_name(item.borrow())?;
                }
                Ok(next)
            });
            let next = named.inspect_err(|_| {
                // HTSJDK loses the records of a chunk that it could not complete, and has no
                // decisions about their names.
                self.records.clear();
                self.places.clear();
                self.decisions.forget(&split(&text, &new_names));
            })?;
            let Some(item) = next else { break };
            let name = Borrow::<SAMRecord>::borrow(&item).getReadName();
            let (place, new) = self.decisions.register(name);
            if new {
                text.push_str(name.unwrap_or_default());
                new_names.push((place, name.map(|_| text.len())));
            }
            self.places.push(place);
            self.records.push(item);
        }
        let mut proportion = self.counts.target;
        let mut discarded = 0;
        if let Input::Chained(first) = &self.source {
            proportion = (proportion / first.getAcceptedFraction()).clamp(0.0, 1.0);
            discarded = first.getDiscardedCount();
        }
        let templates = new_names.len() as i32;
        let keep = self.calculateTemplatesToKeep(templates, proportion);
        self.counts.recordDiscardRecords(discarded);

        let mut order = traversal_order(&split(&text, &new_names));
        self.random.shuffle(&mut order);
        for &index in &order[(templates - keep) as usize..] {
            self.decisions.accepted[new_names[index].0] = true;
        }
        self.total_templates = self.total_templates.wrapping_add(i64::from(templates));
        self.kept_templates = self.kept_templates.wrapping_add(i64::from(keep));
        Ok(!self.places.is_empty())
    }

    fn advance(&mut self) -> Result<Option<I::Item>, SAMException> {
        loop {
            if let Some(&place) = self.places.get(self.cursor) {
                let number = self.cursor;
                self.cursor += 1;
                if self.decisions.accepted[place] {
                    self.counts.recordAcceptedRecord();
                    return Ok(Some(self.records.take(number)));
                }
                self.counts.recordDiscardedRecord();
            } else if !self.bufferNextChunkOfRecords()? {
                return Ok(None);
            }
        }
    }
}

impl<I, C> Iterator for HighAccuracyDownsamplingIterator<I, C>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
    C: RecordChunk<I::Item>,
{
    type Item = Result<I::Item, SAMException>;
    fn next(&mut self) -> Option<Self::Item> {
        if !self.hasNext() {
            return None;
        }
        self.nextRecord().transpose()
    }
}
impl<I, C> CloseableIterator for HighAccuracyDownsamplingIterator<I, C>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
    C: RecordChunk<I::Item>,
{
    fn hasNext(&mut self) -> bool {
        if self.ready.is_none() {
            self.ready = self.advance().transpose();
        }
        self.ready.is_some()
    }
    fn close(&mut self) {}
    fn remove(&mut self) -> Result<(), IteratorError> {
        unsupported_remove()
    }
}
impl<I, C> DownsamplingIterator for HighAccuracyDownsamplingIterator<I, C>
where
    I: Iterator,
    I::Item: Borrow<SAMRecord>,
    C: RecordChunk<I::Item>,
{
    type Record = I::Item;
    /// HTSJDK requires an initial hasNext() to populate the first record.
    fn nextRecord(&mut self) -> Result<Option<Self::Record>, SAMException> {
        let item = self.ready.take().ok_or_else(|| {
            SAMException::withClassName(
                "java.util.NoSuchElementException",
                "Call to next() when hasNext() == false",
            )
        })??;
        self.ready = self.advance()?.map(Ok);
        Ok(Some(item))
    }
    fn getSeenCount(&self) -> i64 {
        self.counts.seen
    }
    fn getAcceptedCount(&self) -> i64 {
        self.counts.accepted
    }
    fn resetStatistics(&mut self) {
        self.counts.resetStatistics();
    }
    fn getTargetProportion(&self) -> f64 {
        self.counts.target
    }
    fn isHigherAccuracy(&self) -> bool {
        true
    }
}

/// The place of the decision about a new name, and where the name ends in the text of the chunk.
type NewName = (usize, Option<usize>);

fn split<'a>(text: &'a str, names: &[NewName]) -> Vec<Option<&'a str>> {
    let mut start = 0;
    names
        .iter()
        .map(|&(_, end)| end.map(|end| &text[std::mem::replace(&mut start, end)..end]))
        .collect()
}

// Equivalence: EQH-PACKED-CHUNK
// Newly seen names start as discarded. All decisions for one batch can be
// stored together because no following batch begins until this one drains.
#[derive(Default)]
struct Decisions {
    /// The place in `accepted` of every name seen so far.
    by_name: FastHashMap<String, usize>,
    no_name: Option<usize>,
    accepted: Vec<bool>,
}
impl Decisions {
    /// The place of the decision about a name, and whether the name is new.
    fn register(&mut self, name: Option<&str>) -> (usize, bool) {
        let known = match name {
            Some(name) => self.by_name.get(name).copied(),
            None => self.no_name,
        };
        if let Some(place) = known {
            return (place, false);
        }
        let place = self.accepted.len();
        self.accepted.push(false);
        match name {
            Some(name) => drop(self.by_name.insert(name.to_owned(), place)),
            None => self.no_name = Some(place),
        }
        (place, true)
    }
    /// Take back the registration of the latest names.
    fn forget(&mut self, latest: &[Option<&str>]) {
        for name in latest {
            match name {
                Some(name) => drop(self.by_name.remove(*name)),
                None => self.no_name = None,
            }
        }
        self.accepted.truncate(self.accepted.len() - latest.len());
    }
}

// java.util.Random has a 48-bit state. Its bounded integer generator rejects
// the incomplete final range, which also affects all later shuffle draws.
struct Shuffle(u64);
impl Shuffle {
    const A: u64 = 0x5deece66d;
    const MASK: u64 = (1_u64 << 48) - 1;
    fn new(seed: i32) -> Self {
        Self((seed as u64 ^ Self::A) & Self::MASK)
    }
    fn below(&mut self, bound: usize) -> usize {
        loop {
            self.0 = self.0.wrapping_mul(Self::A).wrapping_add(11) & Self::MASK;
            let bits = (self.0 >> 17) as usize;
            if bound.is_power_of_two() {
                return ((bound as u64 * bits as u64) >> 31) as usize;
            }
            let value = bits % bound;
            if bits - value + bound <= 1_usize << 31 {
                return value;
            }
        }
    }
    fn shuffle(&mut self, values: &mut [usize]) {
        for end in (2..=values.len()).rev() {
            values.swap(end - 1, self.below(end));
        }
    }
}

/// The places of distinct names in the order of a `java.util.HashSet` to which they were added.
pub(crate) fn traversal_order(names: &[Option<&str>]) -> Vec<usize> {
    let mut set = JavaHashMap::new();
    for (place, &name) in names.iter().enumerate() {
        set.put(name, place);
    }
    set.into_iter().map(|(_, place)| place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        sam_binary_tag_and_value::SAMTagValue as Value, ChainedDownsamplingIterator, SAMFileHeader,
    };
    use std::sync::Arc;

    #[test]
    fn packed_chunks_return_the_same_records() {
        let header = Arc::new(SAMFileHeader::new());
        let records: Vec<_> = (0..4_000)
            .map(|i: usize| {
                let mut record = SAMRecord::new(header.clone());
                let name = (i % 1_000).to_string();
                record.setReadName((!i.is_multiple_of(7)).then_some(name.as_str()));
                record.setFlags(4);
                record.setReadBases(vec![b"ACGT"[i % 4]; i % 50]);
                record.setBaseQualities(vec![(i % 40) as u8; i % 50]);
                record.setValidationStringency(match i % 3 {
                    0 => ValidationStringency::LENIENT,
                    1 => ValidationStringency::STRICT,
                    _ => ValidationStringency::SILENT,
                });
                // A BAM file does not keep the class of the first one.
                let value = [Value::Short(3), Value::Integer(i as i32)][i % 2].clone();
                record.setAttribute("XI", value).unwrap();
                record
            })
            .collect();
        for (proportion, accuracy) in [
            (0.0, 0.1),
            (0.3, 0.1),
            (0.3, 0.004),
            (0.9, 0.5),
            (1.0, 0.01),
        ] {
            let source = || records.iter().cloned();
            let mut plain =
                HighAccuracyDownsamplingIterator::new(source(), proportion, 17).unwrap();
            let mut packed = HighAccuracyDownsamplingIterator::<_, PackedChunk>::with_chunk(
                source(),
                proportion,
                17,
            )
            .unwrap();
            plain.setTargetAccuracy(accuracy).unwrap();
            packed.setTargetAccuracy(accuracy).unwrap();
            let expected: Vec<_> = plain.by_ref().map(Result::unwrap).collect();
            let found: Vec<_> = packed.by_ref().map(Result::unwrap).collect();
            assert_eq!(expected.len(), found.len());
            for (a, b) in expected.iter().zip(&found) {
                assert!(a.equals(b).unwrap(), "{proportion} {accuracy}");
                assert_eq!(a.getValidationStringency(), b.getValidationStringency());
                assert_eq!(a.getSAMString().unwrap(), b.getSAMString().unwrap());
            }
            assert_eq!(expected.is_empty(), proportion == 0.0);
            assert_eq!(plain.getSeenCount(), 4_000);
            assert_eq!(packed.getSeenCount(), 4_000);
            assert_eq!(plain.getAcceptedCount(), packed.getAcceptedCount());
        }
    }

    #[test]
    fn repeated_names_are_decided_like_in_htsjdk() {
        let header = Arc::new(SAMFileHeader::new());
        let records = (0..60).map(|i| {
            let mut record = SAMRecord::new(header.clone());
            let name = format!("r{}", i * 7 % 41 % 27);
            record.setReadName((i % 13 != 5).then_some(name.as_str()));
            record
        });
        // What HTSJDK 5.0.0 returns. The sign - is no name.
        for (proportion, seed, expected) in [
            (
                0.3,
                1,
                "r7 - r22 r9 r9 r3 - r18 - r19 r13 r13 r7 r7 - r22 r9 r9 - r3",
            ),
            (
                0.3,
                2,
                "r0 r8 r15 r23 r4 r4 r18 r19 r20 r0 r0 r8 r8 r15 r23",
            ),
            (
                0.8,
                1,
                "r0 r7 r14 r21 - r15 r22 r2 r9 r2 r9 r16 r23 r3 - r24 r4 r11 r4 r11 r18 r5 \
                 r12 r5 - r19 r26 r6 r13 r6 r13 r0 r7 r0 r7 r14 - r15 r22 r2 r9 r2 r9 r16 \
                 r23 - r3",
            ),
            (
                0.8,
                2,
                "r0 r7 r14 r21 r1 r1 r8 r15 r22 r9 r9 r16 r23 r3 r10 r10 r4 r11 r4 r11 r18 \
                 r5 r12 r5 r19 r26 r6 r6 r20 r0 r7 r0 r7 r14 r1 r8 r1 r8 r15 r22 r9 r9 r16 \
                 r23 r10 r3",
            ),
        ] {
            let mut sampler = HighAccuracyDownsamplingIterator::<_, PackedChunk>::with_chunk(
                records.clone(),
                proportion,
                seed,
            )
            .unwrap();
            sampler.setTargetAccuracy(0.1).unwrap();
            let found: Vec<_> = sampler
                .map(|record| record.unwrap().getReadName().unwrap_or("-").to_owned())
                .collect();
            assert_eq!(found.join(" "), expected);
        }
    }

    #[test]
    fn a_chunk_is_lost_with_an_error_like_in_htsjdk() {
        let header = Arc::new(SAMFileHeader::new());
        let make = |name: Option<String>| {
            let mut record = SAMRecord::new(header.clone());
            record.setReadName(name.as_deref());
            record.setFlags(4);
            record
        };
        // The first stage fails at the record without a name. The names n0 to n3 are in the
        // chunk that is lost, and come again after it.
        let mut records: Vec<_> = (0..46)
            .map(|i| make(Some(format!("a{}", i % 20))))
            .collect();
        records.extend((0..4).map(|i| make(Some(format!("n{i}")))));
        records.push(make(None));
        records.extend((0..30).map(|i| make(Some(format!("{}{}", ["n", "b"][i % 2], i % 15)))));
        // What HTSJDK 5.0.0 returns. The sign ! is an exception, and - is no name.
        for (proportion, seed, expected, seen, accepted) in [
            (
                0.5,
                1,
                "a1 a2 a4 a8 a9 a10 a11 a12 ! - n0 n2 b3 n4 b9 n14 b0 b2 b6 b8 b14",
                50,
                21,
            ),
            (
                0.5,
                2,
                "a1 a4 a8 a9 a10 a11 a13 a14 a15 ! - b3 n4 b5 n6 b7 b13 n14 n1 n3 b4 n7 \
                 n9",
                52,
                23,
            ),
            (
                0.5,
                3,
                "a2 a3 a5 a6 a7 a11 a14 a15 a16 ! - n0 n2 b3 n4 b7 n10 n14 n1 n3 n5 n7 n9 \
                 n11 b12",
                53,
                25,
            ),
            (
                0.8,
                1,
                "a1 a2 a3 a4 a6 a8 a9 a10 a12 a13 a14 a15 a16 a17 a18 a19 a1 a2 a3 a4 a6 \
                 a8 a9 a10 a12 a13 a14 a15 a16 a17 a18 a19 a1 a2 a3 a4 ! - n0 b1 n2 b3 n4 \
                 b5 b7 b9 n10 b11 n12 b13 n14 b0 b2 n3 b4 n5 b6 b8 n11 b12 b14",
                79,
                61,
            ),
            (
                0.8,
                2,
                "a0 a1 a4 a5 a8 a9 a10 a11 a13 ! - b3 n4 b5 n6 b7 n8 b9 n10 b13 n14 b0 n1 \
                 b2 n3 b4 b6 n7 b8 n9 b12 n13",
                46,
                32,
            ),
            (
                0.8,
                3,
                "a0 a2 a3 a4 a5 a6 a7 a8 a11 ! - n0 b1 n2 b3 n4 b5 b7 b9 b11 n14 b0 n1 b2 \
                 n3 b4 n5 n7 n9 n11 b12",
                44,
                31,
            ),
        ] {
            let source = records.iter().cloned();
            let mut sampler = ChainedDownsamplingIterator::new(source, proportion, seed).unwrap();
            sampler.setTargetAccuracy(0.1).unwrap();
            let mut found = Vec::new();
            while sampler.hasNext() {
                found.push(match sampler.nextRecord() {
                    Ok(record) => record.unwrap().getReadName().unwrap_or("-").to_owned(),
                    Err(_) => "!".to_owned(),
                });
            }
            assert_eq!(found.join(" "), expected);
            assert_eq!(sampler.getSeenCount(), seen);
            assert_eq!(sampler.getAcceptedCount(), accepted);
        }
    }
}
