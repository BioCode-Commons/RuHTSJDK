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
//! Records on their way to another thread. There is no counterpart in HTSJDK.
//!
//! A [`SAMRecord`] consists of several allocations, and its getters store what they have
//! decoded. If threads share one, each of its cache lines travels between their CPUs, often more
//! than once. [`PackedRecords`] has the contents of many records in a few pieces of memory that
//! nobody writes to. Every thread makes records of its own from it with [`RecordUnpacker`].

use super::{
    BAMVariableData, DeferredTags, RecordBytes, Reference, RetainedBAM, SAMRecord,
    SAMRecordAttributes, ScalarTags, Value,
};
use crate::htsjdk::samtools::{
    util::BinaryCodec, BinaryTagCodec, Cigar, CigarElement, SAMFileHeader, SAMTag,
    ValidationStringency,
};
use std::sync::{Arc, OnceLock};

/// Where the parts of a record of variable length end. They start where those of the record
/// before end.
#[derive(Clone, Copy, Debug, Default)]
struct Ends {
    bytes: usize,
    elements: usize,
}

/// The contents of a record that are not in [`PackedRecords`] by [`Ends`].
#[derive(Debug)]
struct Fixed {
    ends: Ends,
    reference: i32,
    start: i32,
    mapq: i32,
    flags: i32,
    mate: i32,
    mate_start: i32,
    insert_size: i32,
    stringency: ValidationStringency,
    body: Body,
}

#[derive(Debug)]
enum Body {
    /// The record still has the variable bytes of its BAM file. They are its bytes here.
    Bam(BamFields),
    /// Its bytes here are the name, the text of the CIGAR, the bases, the qualities and, as in a
    /// BAM file, the tags.
    Plain {
        name: Option<usize>,
        cigar_text: Option<usize>,
        cigar: bool,
        bases: Array,
        qualities: Array,
    },
}

#[derive(Clone, Copy, Debug)]
struct BamFields {
    read_length: i32,
    cigar_count: i32,
    attributes_size: i32,
    bases_offset: i32,
    tag_offset: i32,
    /// Whether the tags of the record count as read. HTSJDK's `BAMRecord` answers some questions
    /// about them only then.
    tags_read: bool,
    edited: bool,
    name_size: i16,
}

#[derive(Clone, Copy, Debug)]
enum Array {
    Null,
    /// The array that stands for "*" in SAM text.
    Sentinel,
    Bytes(usize),
}

fn is_array(value: &Value) -> bool {
    matches!(
        value,
        Value::ByteArray(_) | Value::ShortArray(_) | Value::IntArray(_) | Value::FloatArray(_)
    )
}

/// Whether somebody has read the tags of a record from a BAM file. `None` if they are damaged or
/// are no longer those of its bytes, or if they still contain CG.
fn read_tags(record: &SAMRecord, bytes: &[u8], offset: i32) -> Option<bool> {
    let attributes = &record.attributes;
    let list = match attributes.deferred.as_deref() {
        None => attributes.attributes.as_ref().map(|list| &*list.nodes),
        Some(tags) => match tags.decoded.get() {
            None => return Some(!tags.pending()),
            Some(list) => list.as_ref().ok()?.as_ref(),
        },
    };
    let Some(list) = list else {
        return Some(true);
    };
    // The first getter takes a long CIGAR out of CG. If that has failed, it does not tell again.
    let cg = SAMTag::CG.getBinaryTag();
    if list.iter().any(|node| node.tag() == cg) {
        return None;
    }
    if list.iter().any(|node| is_array(node.value())) {
        let length = (bytes.len() as i32).wrapping_sub(offset);
        let original = BinaryTagCodec::readTags(bytes, offset, length, record.stringency);
        if original.ok()?.as_ref() != Some(list) {
            return None;
        }
    }
    Some(true)
}

// Equivalence: EQH-PACKED-RECORDS
/// Whether a BAM file gives this value of a tag back. Its numbers are all of the class Integer, or
/// Long if they are too large for that.
fn survives_bam(value: &Value) -> bool {
    match value {
        Value::String(text) => text.is_ascii() && !text.contains('\0'),
        Value::Long(n) => u32::try_from(*n).is_ok_and(|n| i32::try_from(n).is_err()),
        Value::Character(c) => *c < 128,
        Value::Float(f) => !f.is_nan(),
        Value::Byte(_) | Value::Short(_) => false,
        Value::Integer(_) => true,
        array => is_array(array),
    }
}

// Equivalence: EQH-PACKED-RECORDS
/// Records with one header, in a few pieces of memory.
#[derive(Debug, Default)]
pub struct PackedRecords {
    /// That of all records, if there is any.
    header: Option<Arc<SAMFileHeader>>,
    fixed: Vec<Fixed>,
    bytes: Vec<u8>,
    elements: Vec<CigarElement>,
}

impl PackedRecords {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.fixed.len()
    }
    pub fn is_empty(&self) -> bool {
        self.fixed.is_empty()
    }
    /// Remove all records and keep the memory.
    pub fn clear(&mut self) {
        self.fixed.clear();
        self.trim();
    }
    /// Remove the last record.
    pub fn pop(&mut self) {
        self.fixed.pop();
        self.trim();
    }
    fn ends(&self) -> Ends {
        self.fixed.last().map_or_else(Ends::default, |f| f.ends)
    }
    fn trim(&mut self) {
        let ends = self.ends();
        self.bytes.truncate(ends.bytes);
        self.elements.truncate(ends.elements);
    }

    // Equivalence: EQH-PACKED-RECORDS
    /// Append a copy of a record. Return false and do nothing if a part of its state has no place
    /// here: a header other than that of the records before, a file source, transient attributes,
    /// a tag that a BAM file would change, a reference that is not from the header, or edits of a
    /// record from a BAM file.
    pub fn push(&mut self, record: &SAMRecord) -> bool {
        let done = self.append(record).is_some();
        if !done {
            self.trim();
        }
        done
    }

    fn append(&mut self, record: &SAMRecord) -> Option<()> {
        if record.source.is_some() || record.transient.get().is_some() {
            return None;
        }
        if !same(&self.header, &record.header) {
            if !self.is_empty() {
                return None;
            }
            self.header = record.header.clone();
        }
        let header = record.header.as_deref();
        let index = |reference: &Reference| {
            let index = *reference.index.get()?;
            let name = SAMRecord::sharedReferenceName(index, header).ok()?;
            // The names can be from another header, for example that of a CRAM reader.
            let same = Arc::ptr_eq(name, &reference.name) || **name == *reference.name;
            same.then_some(index)
        };
        let (reference, mate) = (index(&record.reference)?, index(&record.mate)?);
        let body = if record.retained_bam.is_some() {
            Body::Bam(self.append_bam(record)?)
        } else {
            self.append_plain(record)?
        };
        self.fixed.push(Fixed {
            ends: Ends {
                bytes: self.bytes.len(),
                elements: self.elements.len(),
            },
            reference,
            start: record.start,
            mapq: record.mapq,
            flags: record.flags,
            mate,
            mate_start: record.mate_start,
            insert_size: record.insert_size,
            stringency: record.stringency,
            body,
        });
        Some(())
    }

    fn append_bam(&mut self, record: &SAMRecord) -> Option<BamFields> {
        let raw = record.reusableBAM()?;
        // The bases, the qualities and the arrays of tags can be edited in place through handles,
        // which does not make the block stale. The validation does not read the bases.
        let block = record.retained_bam.as_ref()?;
        let cache = block.recovered.as_deref();
        let read_bases = cache.is_some_and(|cache| cache.bases.get().is_some());
        if record.bases.is_some() || read_bases || !block.name_length_valid {
            return None;
        }
        let cigar_count = record.bam_cigar_count?;
        // The words of a long CIGAR were in a tag, which the reader has removed.
        if let Some(cigar) = record.cigar.get() {
            if cigar.numCigarElements() != cigar_count {
                return None;
            }
        }
        let read_length = record.bam_read_length?;
        // The validation reads the qualities. Equal bytes tell that nobody has edited them.
        let cached = || cache?.qualities.get()?.as_ref();
        if let Some(qualities) = record.qualities.as_ref().or_else(cached) {
            let length = usize::try_from(read_length).ok()?;
            let offset = usize::try_from(raw.bases_offset).ok()? + length.div_ceil(2);
            let packed = raw.bytes.get(offset..)?.get(..length)?;
            let missing = packed.first().is_none_or(|&q| q == 0xff);
            if RecordBytes::current(qualities) != if missing { &[] } else { packed } {
                return None;
            }
        }
        // As in BAMRecord.
        let tag_offset = raw
            .bases_offset
            .wrapping_add(read_length.wrapping_add(1) / 2)
            .wrapping_add(read_length);
        let tags_read = read_tags(record, &raw.bytes, tag_offset)?;
        self.bytes.extend_from_slice(&raw.bytes);
        Some(BamFields {
            read_length,
            cigar_count,
            attributes_size: raw.attributes_size,
            bases_offset: raw.bases_offset,
            tag_offset,
            tags_read,
            edited: block.edited,
            name_size: raw.name_size,
        })
    }

    // Equivalence: EQH-CRAM-AHEAD
    fn append_plain(&mut self, record: &SAMRecord) -> Option<Body> {
        let attributes = &record.attributes;
        if attributes.without_cg.get().is_some()
            || record.bam_read_length.is_some()
            || record.bam_cigar_count.is_some()
        {
            return None;
        }
        let mut text = |text: Option<&str>| {
            text.map(|text| {
                self.bytes.extend_from_slice(text.as_bytes());
                text.len()
            })
        };
        let name = text(record.name.as_deref());
        let cigar_text = text(record.cigar_text.get().map(Box::as_ref));
        let mut array = |array: &Option<Arc<RecordBytes>>| match array {
            None => Array::Null,
            Some(array) if array.is_sentinel() => Array::Sentinel,
            Some(array) => {
                let bytes = RecordBytes::current(array);
                self.bytes.extend_from_slice(bytes);
                Array::Bytes(bytes.len())
            }
        };
        let bases = array(&record.bases);
        let qualities = array(&record.qualities);
        let cigar = record.cigar.get();
        if let Some(cigar) = cigar {
            self.elements.extend_from_slice(cigar.getCigarElements());
        }
        // Plain CRAM records can already have scalar bytes. Put their
        // fields in list order and use the writer's integer widths.
        if let Some(tags) = attributes.deferred.as_deref() {
            tags.callback.get()?;
            let (index, bytes) = tags.indexed()?;
            let mut encoded = Vec::with_capacity(bytes.len());
            index.rewrite(bytes, &[], &mut encoded)?;
            self.bytes.extend_from_slice(&encoded);
        } else {
            let mut last = None;
            let mut output = BinaryCodec::borrowed_writer(&mut self.bytes);
            let mut output = BinaryTagCodec::new(&mut output);
            let nodes = attributes.attributes.as_ref().map(|list| &list.nodes);
            for node in nodes.into_iter().flat_map(|head| head.iter()) {
                // The list from the bytes will have this order.
                if last.is_some_and(|last| last >= node.tag()) || !survives_bam(node.value()) {
                    return None;
                }
                last = Some(node.tag());
                let written = output.writeTag(node.tag(), node.value(), node.isUnsignedArray());
                written.ok()?;
            }
        }
        Some(Body::Plain {
            name,
            cigar_text,
            cigar: cigar.is_some(),
            bases,
            qualities,
        })
    }
}

/// The parts of variable length of a packed record, as they are in memory.
pub(crate) struct PackedParts<'a> {
    pub(crate) name: &'a [u8],
    pub(crate) cigar: PackedCigar<'a>,
    /// Not those from a BAM file, which can only be letters.
    pub(crate) bases: &'a [u8],
    pub(crate) read_length: usize,
    /// None if they are missing.
    pub(crate) qualities: Option<&'a [u8]>,
    /// As in a BAM file.
    pub(crate) tags: &'a [u8],
}
pub(crate) enum PackedCigar<'a> {
    Words(&'a [u8]),
    Elements(&'a [CigarElement]),
}

impl PackedRecords {
    /// The parts of the last record, if all of them are there and have the lengths they should.
    pub(crate) fn last_parts(&self) -> Option<PackedParts<'_>> {
        let (fixed, before) = self.fixed.split_last()?;
        let first = before.last().map_or_else(Ends::default, |f| f.ends);
        let bytes = &self.bytes[first.bytes..];
        match fixed.body {
            Body::Bam(fields) => {
                let read_length = usize::try_from(fields.read_length).ok()?;
                let name_size = usize::try_from(fields.name_size).ok()?;
                let cigar_size = usize::try_from(fields.cigar_count).ok()?.checked_mul(4)?;
                let (name, rest) = bytes.split_at_checked(name_size)?;
                let (cigar, rest) = rest.split_at_checked(cigar_size)?;
                if fields.bases_offset as usize != name_size + cigar_size {
                    return None;
                }
                let rest = rest.get(read_length.div_ceil(2)..)?;
                let (qualities, tags) = rest.split_at_checked(read_length)?;
                Some(PackedParts {
                    name: name.strip_suffix(b"\0")?,
                    cigar: PackedCigar::Words(cigar),
                    bases: &[],
                    read_length,
                    qualities: Some(qualities).filter(|q| q.first().is_some_and(|&q| q != 0xff)),
                    tags,
                })
            }
            Body::Plain {
                name,
                cigar_text,
                cigar,
                bases,
                qualities,
            } => {
                let mut bytes = Parts(bytes);
                let name = bytes.take(name?);
                bytes.take(cigar_text.unwrap_or(0));
                let mut array = |array| match array {
                    Array::Null => None,
                    Array::Sentinel => Some(None),
                    Array::Bytes(length) => Some(Some(bytes.take(length))),
                };
                let bases = array(bases)?.unwrap_or_default();
                let qualities = array(qualities)?;
                Some(PackedParts {
                    name,
                    cigar: PackedCigar::Elements(
                        self.elements.get(first.elements..).filter(|_| cigar)?,
                    ),
                    bases,
                    read_length: bases.len(),
                    qualities,
                    tags: bytes.0,
                })
            }
        }
    }

    /// The unpacked record gives no warnings. It is for a record that has given its own already.
    pub(crate) fn silence_last(&mut self) {
        if let Some(last) = self.fixed.last_mut() {
            last.stringency = ValidationStringency::SILENT;
        }
    }
}

fn same(a: &Option<Arc<SAMFileHeader>>, b: &Option<Arc<SAMFileHeader>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

// Equivalence: EQH-PACKED-RECORDS
/// Makes records from [`PackedRecords`], one after the other in the same place. The records and
/// all that their getters decode belong to the thread, including the names of the references,
/// whose counts every new record changes.
pub struct RecordUnpacker {
    names: Vec<Option<Arc<str>>>,
    unmapped: Arc<str>,
    record: SAMRecord,
}

impl Default for RecordUnpacker {
    fn default() -> Self {
        Self {
            names: Vec::new(),
            unmapped: Arc::from(SAMRecord::NO_ALIGNMENT_REFERENCE_NAME),
            record: SAMRecord::new(None),
        }
    }
}
impl RecordUnpacker {
    pub fn new() -> Self {
        Self::default()
    }

    fn turn_to(&mut self, header: &Option<Arc<SAMFileHeader>>) {
        let dictionary = header.as_ref().map(|h| h.getSequenceDictionary());
        let count = dictionary.map_or(0, |d| d.size());
        self.names = vec![None; usize::try_from(count).unwrap_or(0)];
        self.record = SAMRecord::new(header.clone());
    }

    fn reference(&mut self, index: i32) -> Reference {
        let name = match usize::try_from(index) {
            Err(_) => self.unmapped.clone(),
            Ok(i) => {
                let header = self.record.header.as_deref();
                let name = SAMRecord::sharedReferenceName(index, header);
                let name = name.expect("the header is that of the record");
                self.names[i]
                    .get_or_insert_with(|| Arc::from(name.as_ref()))
                    .clone()
            }
        };
        Reference {
            name,
            index: OnceLock::from(index),
        }
    }

    /// The record with this number. It is equal to the one that was packed, and its tags count as
    /// read if those of the packed one did. An error or a warning that the packed record has given
    /// already in a getter, and gives only once, comes again from the unpacked one.
    pub fn unpack(&mut self, records: &PackedRecords, number: usize) -> &SAMRecord {
        self.record = self.make(records, number);
        &self.record
    }

    // Equivalence: EQH-PACKED-CHUNK
    /// `unpack`, but the caller owns the record.
    pub fn unpack_owned(&mut self, records: &PackedRecords, number: usize) -> SAMRecord {
        let record = self.make(records, number);
        self.record.header.clone_from(&record.header);
        record
    }

    fn make(&mut self, records: &PackedRecords, number: usize) -> SAMRecord {
        if !same(&self.record.header, &records.header) {
            self.turn_to(&records.header);
        }
        let fixed = &records.fixed[number];
        let first = number
            .checked_sub(1)
            .map_or_else(Ends::default, |n| records.fixed[n].ends);
        let bytes = &records.bytes[first.bytes..fixed.ends.bytes];
        let reference = self.reference(fixed.reference);
        let mate = self.reference(fixed.mate);
        let header = self.record.header.take();
        let mut record =
            SAMRecord::with_initial_fields(header, reference, mate, None, None, OnceLock::new());
        record.start = fixed.start;
        record.mapq = fixed.mapq;
        record.flags = fixed.flags;
        record.mate_start = fixed.mate_start;
        record.insert_size = fixed.insert_size;
        record.stringency = fixed.stringency;
        match fixed.body {
            Body::Bam(fields) => fields.unpack(bytes, &mut record),
            Body::Plain {
                name,
                cigar_text,
                cigar,
                bases,
                qualities,
            } => {
                let mut bytes = Parts(bytes);
                record.name = name.map(|n| bytes.text(n).into());
                if let Some(length) = cigar_text {
                    record.cigar_text = OnceLock::from(Box::from(bytes.text(length)));
                }
                record.bases = bytes.array(bases);
                record.qualities = bytes.array(qualities);
                if cigar {
                    let elements = &records.elements[first.elements..fixed.ends.elements];
                    let cigar = Cigar::fromCigarElements(elements.to_vec());
                    record.cigar = OnceLock::from(cigar);
                }
                record.attributes = plain_tags(bytes.0, fixed.stringency);
            }
        }
        record
    }
}

impl BamFields {
    fn unpack(&self, bytes: &[u8], record: &mut SAMRecord) {
        record.bam_read_length = Some(self.read_length);
        record.bam_cigar_count = Some(self.cigar_count);
        record.retained_bam = Some(RetainedBAM {
            original: Arc::new(BAMVariableData {
                bytes: bytes.to_vec(),
                attributes_size: self.attributes_size,
                name_size: self.name_size,
                bases_offset: self.bases_offset,
                read_length: self.read_length,
            }),
            name_length_valid: true,
            stale: false,
            edited: self.edited,
            recovered: Some(Box::default()),
            eager: OnceLock::new(),
        });
        record.deferBAMAttributes(self.tag_offset, None);
        if self.tags_read {
            let read = record.prepareLookup();
            read.expect("the tags of the packed record were not damaged");
        }
    }
}

/// Takes the parts from the bytes of a plain record.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn take(&mut self, length: usize) -> &'a [u8] {
        let (part, rest) = self.0.split_at(length);
        self.0 = rest;
        part
    }
    fn text(&mut self, length: usize) -> &'a str {
        std::str::from_utf8(self.take(length)).expect("this was a string")
    }
    fn array(&mut self, array: Array) -> Option<Arc<RecordBytes>> {
        match array {
            Array::Null => None,
            Array::Sentinel => Some(Arc::default()),
            Array::Bytes(length) => Some(RecordBytes::from_array(self.take(length).to_vec())),
        }
    }
}

/// The tags of a record that is not from a BAM file. Those that [`ScalarTags`] can index stay as
/// they are until a getter needs them. As in the packed record they count as read, and nothing
/// moves a CIGAR out of them.
fn plain_tags(bytes: &[u8], policy: ValidationStringency) -> SAMRecordAttributes {
    let index = if bytes.is_empty() {
        None
    } else {
        ScalarTags::skim(bytes)
    };
    let Some(index) = index else {
        let list = BinaryTagCodec::readTags(bytes, 0, bytes.len() as i32, policy);
        return SAMRecordAttributes::fromBinaryAttributes(list.expect("the codec wrote them"));
    };
    let tags = DeferredTags::encoded(bytes.to_vec(), index, policy);
    SAMRecordAttributes {
        deferred: Some(Box::new(tags)),
        ..SAMRecordAttributes::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::htsjdk::samtools::{
        SAMFileWriterFactory, SAMSequenceRecord, SAMTagValue, SamInputResource, SamReader,
        SamReaderFactory,
    };
    use std::io::Cursor;

    const SAM: &str = "@HD\tVN:1.6\tSO:coordinate\n@SQ\tSN:one\tLN:1000\n@SQ\tSN:two\tLN:1000\n@RG\tID:g\tSM:s\n\
        a\t99\tone\t10\t60\t4M2I4M\t=\t40\t40\tACGTACGTAC\tABCDEFGHIJ\tRG:Z:g\tNM:i:2\tOQ:Z:JJJJJJJJJJ\n\
        b\t65\tone\t20\t0\t5M\ttwo\t7\t0\tACGTN\t*\n\
        c\t147\ttwo\t30\t60\t3S4M\tone\t10\t-40\tNNNACGT\tIIIIIII\tXA:B:c,1,-2\n\
        e\t256\ttwo\t31\t255\t7M\t*\t0\t0\t*\t*\tRG:Z:g\n\
        d\t4\t*\t0\t0\t*\t*\t0\t0\tAC\t!!\n";

    fn read(policy: ValidationStringency, input: &[u8]) -> Vec<SAMRecord> {
        let mut factory = SamReaderFactory::make();
        factory.setValidationStringency(policy);
        let input = SamInputResource::ofInputStream(Cursor::new(input));
        let mut reader = factory.openResource(input).unwrap();
        let records = reader.iterator().unwrap().map(|record| record.unwrap());
        records.collect()
    }

    /// The records from SAM text and from a BAM file.
    fn inputs(policy: ValidationStringency) -> [Vec<SAMRecord>; 2] {
        inputs_of(policy, SAM)
    }
    fn inputs_of(policy: ValidationStringency, sam: &str) -> [Vec<SAMRecord>; 2] {
        let records = read(policy, sam.as_bytes());
        let header = records[0].sharedHeader().unwrap().clone();
        let mut bam = Vec::new();
        let writer = SAMFileWriterFactory::new();
        let writer = writer.makeBAMWriterBorrowed(header, true, &mut bam);
        let mut writer = writer.unwrap();
        for record in &records {
            writer.addAlignment(record.clone()).unwrap();
        }
        writer.close().unwrap();
        drop(writer);
        [records, read(policy, &bam)]
    }
    const POLICIES: [ValidationStringency; 2] =
        [ValidationStringency::STRICT, ValidationStringency::SILENT];

    /// A header of its own with these names, which have the names in `SAM` as aliases.
    fn header(names: [&str; 2]) -> Arc<SAMFileHeader> {
        let mut header = SAMFileHeader::new();
        for (name, alias) in names.into_iter().zip(["one", "two"]) {
            let sequence = SAMSequenceRecord::new(name, 1000).unwrap();
            header.addSequence(sequence).unwrap();
            let dictionary = header.getSequenceDictionaryMut();
            dictionary.addSequenceAlias(name, alias).unwrap();
        }
        Arc::new(header)
    }

    /// What a record tells, first whether its tags count as read.
    fn fields(r: &SAMRecord) -> String {
        format!(
            "{:?}",
            (
                (
                    r.isUnsignedArrayAttribute("NM"),
                    r.isUnsignedArrayAttribute("XA")
                ),
                (
                    r.getReadName(),
                    r.getFlags(),
                    r.getReferenceName(),
                    r.getReferenceIndex()
                ),
                (
                    r.getAlignmentStart(),
                    r.getMappingQuality(),
                    r.getCigarOrNull()
                ),
                (
                    r.getMateReferenceName(),
                    r.getMateReferenceIndex(),
                    r.getMateAlignmentStart()
                ),
                (
                    r.getInferredInsertSize(),
                    r.getReadLength(),
                    r.getReadBases()
                ),
                (
                    r.isNullSequenceSentinel(),
                    r.getBaseQualities(),
                    r.isNullQualitiesSentinel()
                ),
                (
                    r.getBinaryAttributes(),
                    r.getReadGroup(),
                    r.getOriginalBaseQualities()
                ),
                (
                    r.getValidationStringency(),
                    r.getVariableBinaryRepresentation()
                ),
                (
                    r.getAttributesBinarySize(),
                    r.getReadNameLength(),
                    r.getAlignmentEnd()
                ),
            )
        )
    }

    #[test]
    fn unpacked_records_equal_the_packed_ones() {
        for (input, mut records) in POLICIES.into_iter().flat_map(inputs).enumerate() {
            let mut packed = PackedRecords::new();
            if input % 2 == 0 {
                // Null, an empty array and the array for "*" are three values.
                let mut other = records[0].clone();
                other.setReadBases(None);
                other.setBaseQualities(None);
                other.setReadName(None);
                records.push(other.clone());
                other.setReadBases(Vec::new());
                other.setCigar(None);
                records.push(other);
            }
            for record in &records {
                assert!(packed.push(record), "{record:?}");
                packed.pop();
                assert!(packed.push(record));
            }
            assert_eq!(packed.len(), records.len());
            let expected: Vec<_> = records.iter().map(fields).collect();
            let mut own = RecordUnpacker::new();
            for i in (0..records.len()).chain([1, 0, 3]) {
                assert_eq!(fields(own.unpack(&packed, i)), expected[i]);
                let record = own.unpack(&packed, i);
                if record.getReadName().is_some() {
                    assert!(record.equals(&records[i]).unwrap());
                }
            }
            // One block has one header, and one unpacker can read blocks with different ones.
            let mut other = PackedRecords::new();
            assert!(!packed.push(&inputs(ValidationStringency::STRICT)[1][0]));
            assert!(other.push(&inputs(ValidationStringency::STRICT)[1][0]));
            own.unpack(&other, 0);
            assert_eq!(fields(own.unpack(&packed, 0)), expected[0]);
            packed.clear();
            assert!(packed.is_empty() && packed.bytes.is_empty());
        }
    }

    #[test]
    fn edits_are_packed_or_refused() {
        type Edit = fn(&mut SAMRecord);
        // Whether a record from SAM text and one from a BAM file can be packed after the edit.
        let edits: [(bool, bool, Edit); 21] = [
            (true, false, |r| r.getBaseQualitiesMut().unwrap()[1] ^= 1),
            (true, false, |r| r.getReadBasesMut().unwrap()[1] = b'T'),
            (true, false, |r| {
                r.getBaseQualitiesBuffer().unwrap().edit()[1] ^= 1
            }),
            (true, false, |r| {
                r.getReadBasesBuffer().unwrap().edit()[1] = b'T'
            }),
            (true, false, |r| r.setBaseQualities(None)),
            (true, false, |r| r.setReadName("other")),
            (true, false, |r| r.setCigarString("10M")),
            (true, false, |r| r.setAttribute(SAMTag::NM, None).unwrap()),
            // A record from a BAM file keeps these tags encoded, but not its whole block.
            (true, false, |r| {
                r.setAttribute(SAMTag::NM, SAMTagValue::Integer(9)).unwrap()
            }),
            (true, false, |r| {
                r.setAttribute(SAMTag::PG, SAMTagValue::from("p")).unwrap()
            }),
            (true, false, |r| r.setAttribute("X9", None).unwrap()),
            (true, false, |r| r.eagerDecode().unwrap()),
            (false, false, |r| r.setReferenceName("three").unwrap()),
            (false, false, |r| r.setMateReferenceName("three").unwrap()),
            (false, false, |r| r.setHeader(None).unwrap()),
            (false, false, |r| r.set_duplicate_score(1)),
            // The same names from another header, and names that are aliases there.
            (true, true, |r| {
                r.setHeaderStrict(header(["one", "two"])).unwrap()
            }),
            (false, false, |r| {
                r.setHeaderStrict(header(["1", "2"])).unwrap()
            }),
            (true, true, |r| r.setFlags(83)),
            (true, true, |r| r.setAlignmentStart(12)),
            (true, true, |r| r.setMappingQuality(3)),
        ];
        for policy in POLICIES {
            for (i, &(plain, bam, edit)) in edits.iter().enumerate() {
                for (mut records, packs) in inputs(policy).into_iter().zip([plain, bam]) {
                    let record = &mut records[0];
                    edit(record);
                    let mut packed = PackedRecords::new();
                    assert_eq!(packed.push(record), packs, "{i}");
                    assert_eq!(packed.len(), usize::from(packs));
                    if packs {
                        let mut own = RecordUnpacker::new();
                        assert_eq!(fields(own.unpack(&packed, 0)), fields(record));
                    }
                }
            }
        }
    }

    #[test]
    fn tags_with_arrays_are_packed_with_their_present_values() {
        for policy in POLICIES {
            for (records, bam) in inputs(policy).iter().zip([false, true]) {
                let (record, mut own) = (&records[2], RecordUnpacker::new());
                let array = || match record.getAttribute("XA").unwrap() {
                    Some(SAMTagValue::ByteArray(array)) => array,
                    other => panic!("{other:?}"),
                };
                let mut packed = PackedRecords::new();
                assert!(packed.push(record));
                let old = array().get(0).unwrap();
                assert!(packed.push(record), "read");
                array().set(0, old + 1).unwrap();
                assert_eq!(packed.push(record), !bam);
                if !bam {
                    assert_eq!(fields(own.unpack(&packed, 2)), fields(record));
                }
                array().set(0, old).unwrap();
                assert_eq!(fields(own.unpack(&packed, 1)), fields(record));
            }
        }
    }

    /// Only the first getter of a tag tells that the CIGAR in CG is damaged. A copy that is made
    /// before tells it again, and one that is made afterwards could not.
    #[test]
    fn a_record_whose_damage_was_reported_is_refused() {
        let sam = "@HD\tVN:1.6\n@SQ\tSN:one\tLN:1000\n\
            a\t0\tone\t1\t60\t4S4N\t*\t0\t0\tACGT\tIIII\tCG:Z:4M\tNM:i:1\n";
        let [_, records] = inputs_of(ValidationStringency::SILENT, sam);
        let (record, mut packed) = (&records[0], PackedRecords::new());
        assert!(packed.push(record));
        assert!(record.getAttribute("NM").is_err());
        assert!(record.getAttribute("NM").is_ok());
        assert!(!packed.push(record));
        let mut own = RecordUnpacker::new();
        let copy = own.unpack(&packed, 0);
        assert!(copy.getAttribute("NM").is_err() && copy.getAttribute("NM").is_ok());
    }

    /// Unpacked tags must not count as unread ones of a BAM file: in HTSJDK a record from SAM text
    /// is not a `BAMRecord`.
    #[test]
    fn tags_of_plain_records_keep_their_values_and_their_state() {
        let ok: [SAMTagValue; 14] = [
            SAMTagValue::Float(-0.5),
            SAMTagValue::Integer(0),
            SAMTagValue::Integer(200),
            SAMTagValue::Integer(-300),
            SAMTagValue::Integer(i32::MIN),
            SAMTagValue::Integer(i32::MAX),
            SAMTagValue::Long(1 << 31),
            SAMTagValue::Long(u32::MAX.into()),
            SAMTagValue::Character(b'~'.into()),
            SAMTagValue::from(""),
            SAMTagValue::from(vec![1u8, 255]),
            SAMTagValue::from(vec![-1i16, 2]),
            SAMTagValue::from(vec![-1i32, 2]),
            SAMTagValue::from(vec![0.5f32]),
        ];
        let refused: [SAMTagValue; 7] = [
            SAMTagValue::Byte(-3),
            SAMTagValue::Short(-300),
            SAMTagValue::Long(5),
            SAMTagValue::Character(0xe9),
            SAMTagValue::Float(f32::NAN),
            SAMTagValue::from("caf\u{e9}"),
            SAMTagValue::from("a\0b"),
        ];
        let [plain, _] = inputs(ValidationStringency::STRICT);
        let mut own = RecordUnpacker::new();
        for (value, packs) in ok
            .map(|v| (v, true))
            .into_iter()
            .chain(refused.map(|v| (v, false)))
        {
            for all in [false, true] {
                let mut record = plain[0].clone();
                if !all {
                    record.clearAttributes();
                }
                record.setAttribute("X0", value.clone()).unwrap();
                let mut packed = PackedRecords::new();
                assert_eq!(packed.push(&record), packs, "{value:?}");
                assert_eq!(packed.bytes.is_empty(), !packs);
                if packs {
                    assert_eq!(fields(own.unpack(&packed, 0)), fields(&record));
                    let unread = own.unpack(&packed, 0);
                    assert_eq!(unread.getAttribute("X0"), record.getAttribute("X0"));
                    assert_eq!(unread.getAttribute("NM"), record.getAttribute("NM"));
                }
            }
        }
        let edits: [fn(&mut SAMRecord) -> String; 5] = [
            |r| format!("{:?}", r.isUnsignedArrayAttribute("X0")),
            |r| format!("{:?}", r.isUnsignedArrayAttribute("NM")),
            |r| format!("{:?}", r.tryClearAttributes()),
            |r| format!("{:?}", r.setAttribute("NM", None)),
            |r| format!("{:?} {:?}", r.getCigar(), r.getAttribute(SAMTag::CG)),
        ];
        for tag in ["X0", "CG"] {
            let mut record = plain[0].clone();
            let array = SAMTagValue::from(vec![160i32, 2]);
            record.setUnsignedArrayAttribute(tag, array).unwrap();
            for record in [&record, &plain[0]] {
                let mut packed = PackedRecords::new();
                assert!(packed.push(record));
                for edit in edits {
                    let (mut a, mut b) = (record.clone(), own.unpack(&packed, 0).clone());
                    assert_eq!(edit(&mut b), edit(&mut a));
                    assert_eq!(fields(&b), fields(&a));
                }
            }
        }
    }
}
