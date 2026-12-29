//! A slice before its reference request. Like PackedRecords, the variable
//! fields live in a byte buffer. Unlike a SAM record it has edits in place
//! of the bases, CIGAR and MD/NM tags.
// See EQH-CRAM-AHEAD
use super::{MAX_RECORDS, MIB};
use crate::htsjdk::samtools::{
    binary_tag_codec,
    cram::{
        build::CRAMReferenceRegion,
        encoding::{
            reader::CramRecordReader,
            readfeatures::{Bases, Insertion, Scores, SoftClip},
        },
        r#ref::ReferenceContext,
        structure::{
            CRAMCompressionRecord as Record, CRAMReadFeature as Feature,
            CRAMRecordReadFeatures as Features, CompressionHeader, DataSeries, DecodeResult,
            EncodingDescriptor, EncodingID, Slice, SliceBlocksReadStreams,
        },
        thrown,
    },
    util::Log,
    BinaryTagCodec, RecordBytes, SAMFileHeader, SAMRecord, SAMTag, SAMTagValue as Value,
    ValidationStringency,
};
use std::{
    io,
    sync::{Arc, Mutex},
};

/// No experimental codecs (they log), recursive lengths or large Huffman alphabets.
fn supported(descriptor: &EncodingDescriptor) -> bool {
    let params = descriptor.getEncodingParameters();
    match descriptor.getEncodingID() {
        EncodingID::EXTERNAL | EncodingID::BYTE_ARRAY_STOP => true,
        EncodingID::BETA => params.len() <= 10, // Two ITF8 values, e.g. absolute positions.
        EncodingID::HUFFMAN => params.len() <= 64,
        EncodingID::BYTE_ARRAY_LEN => {
            // Two children, each with a one-byte parameter length.
            let [length, size, rest @ ..] = params else {
                return false;
            };
            (*length == EncodingID::EXTERNAL.getId() as u8
                || *length == EncodingID::HUFFMAN.getId() as u8)
                && *size <= 64
                && rest.get(*size as usize) == Some(&(EncodingID::EXTERNAL.getId() as u8))
        }
        _ => false,
    }
}

pub(crate) struct Plan<'a> {
    header: &'a CompressionHeader,
    reference: ReferenceContext,
    first: i32,
    count: i32,
    counter: i64,
    check_md_nm: bool,
}

impl<'a> Plan<'a> {
    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn new(
        header: &'a CompressionHeader,
        reference: ReferenceContext,
        first: i32,
        count: i32,
        counter: i64,
    ) -> Option<Self> {
        if !(1..=MAX_RECORDS).contains(&count) || !header.isPreserveReadNames() {
            return None;
        }
        header.getSubstitutionMatrix()?;
        for &ds in DataSeries::values() {
            if header
                .getEncodingMap()
                .getEncodingDescriptorForDataSeries(ds)
                .is_some_and(|d| !supported(&d))
            {
                return None;
            }
        }
        if !header.getTagEncodingMap().values().all(supported) {
            return None;
        }
        // Bound duplicate checks. A row too wide for the scalar index
        // uses the ordinary list when its record is delivered.
        let mut check_md_nm = false;
        for row in header.getTagIDDictionary()? {
            if row.len() > 64 {
                return None;
            }
            for (i, key) in row.iter().enumerate() {
                let name = key.get(..2)?;
                check_md_nm |= matches!(name, b"MD" | b"NM");
                if !name.is_ascii()
                    || matches!(name, b"RG" | b"CG" | b"cF")
                    || row[..i].iter().any(|k| &k[..2] == name)
                {
                    return None;
                }
            }
        }
        Some(Self {
            header,
            reference,
            first,
            count,
            counter,
            check_md_nm,
        })
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn read(self, streams: &mut SliceBlocksReadStreams) -> Option<PackedSlice> {
        let mut reader = CramRecordReader::new(
            self.header,
            self.reference,
            streams,
            ValidationStringency::SILENT,
        )
        .ok()?;
        let mut batch = PackedSlice::new();
        let mut records = Vec::with_capacity(self.count as usize);
        let mut start = self.first;
        let mut bases_left = 4 * MIB;
        for i in 0..self.count {
            let tags = batch.bytes.len();
            let mut record = reader
                .read_record::<true>(
                    self.counter.wrapping_add(i64::from(i)),
                    start,
                    &mut batch.bytes,
                )
                .ok()?;
            start = record.getAlignmentStart();
            record.resolveQualityScores().ok()?;
            // Names are preserved, so resolving the links cannot replace them.
            let name = record.getReadName()?;
            let name_len = name.len() as u16;
            let qualities = record.getQualityScores();
            let bases = record.getReadBases();
            // The byte arena also bounds the names, qualities and unplaced
            // bases kept in the temporary records. Bound restored bases too.
            bases_left = bases_left.checked_sub(record.getReadLength() as usize)?;
            if name.len() > 4096 {
                return None;
            }
            let body = batch.bytes.len();
            let (stored_md, stored_nm) = if self.check_md_nm {
                let fields = &batch.bytes[tags..body];
                let md = SAMTag::MD.getBinaryTag();
                let nm = SAMTag::NM.getBinaryTag();
                if let Some(index) = binary_tag_codec::ScalarTags::skim(fields) {
                    (index.contains(md), index.contains(nm))
                } else {
                    let head = BinaryTagCodec::readTags(
                        fields,
                        0,
                        fields.len() as i32,
                        ValidationStringency::SILENT,
                    )
                    .ok()??;
                    (head.find(md).is_some(), head.find(nm).is_some())
                }
            } else {
                (false, false)
            };
            batch.append(name.as_bytes())?;
            let qualities_len = qualities.len() as u32;
            batch.append(qualities)?;
            batch.append(bases)?;
            let edits = batch.edits.len();
            for feature in std::mem::take(record.getReadFeaturesMut()) {
                batch.edit(feature)?;
            }
            batch.fixed.push(Fixed {
                tags: tags as u32,
                body: body as u32,
                name: name_len,
                qualities: qualities_len,
                reference: record.getReferenceIndex(),
                alignment_end: record.getAlignmentEnd(),
                stored_md,
                stored_nm,
                unknown: record.isUnknownBases(),
                unmapped: record.isSegmentUnmapped(),
                edits: edits as u32,
                end: batch.edits.len() as u32,
                start,
                length: record.getReadLength(),
                mapq: record.getMappingQuality(),
                group: record.getReadGroupID(),
                ..Fixed::default()
            });
            records.push(record);
        }
        Slice::restore_mates(&mut records, self.counter).ok()?;
        for (fixed, r) in batch.fixed.iter_mut().zip(records) {
            fixed.flags = r.sam_flags();
            fixed.insert = r.getTemplateSize();
            if r.isReadPaired() {
                fixed.mate = r.getMateReferenceIndex();
                fixed.mate_start = r.getMateAlignmentStart().max(0);
            } else {
                fixed.mate = -1;
            }
        }
        Some(batch)
    }
}

#[derive(Default)]
struct Fixed {
    tags: u32,
    body: u32,
    name: u16,
    stored_md: bool,
    stored_nm: bool,
    unknown: bool,
    unmapped: bool,
    qualities: u32,
    reference: i32,
    alignment_end: i32,
    edits: u32,
    end: u32,
    start: i32,
    length: i32,
    mapq: i32,
    group: i32,
    flags: i32,
    insert: i32,
    mate: i32,
    mate_start: i32,
}

enum Edit {
    Inline(Feature),
    Array {
        op: i8,
        pos: i32,
        start: u32,
        end: u32,
    },
}

pub(crate) struct PackedSlice {
    fixed: Vec<Fixed>,
    bytes: Vec<u8>,
    edits: Vec<Edit>,
}

// Only the three flat allocations survive a job. Reuse one spare across
// all readers, including a reader that has just finished its last slice.
static SPARE: Mutex<Option<PackedSlice>> = Mutex::new(None);

impl PackedSlice {
    fn new() -> Self {
        SPARE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .unwrap_or_else(|| Self {
                fixed: Vec::with_capacity(MAX_RECORDS as usize),
                bytes: Vec::with_capacity(4 * MIB),
                edits: Vec::with_capacity(MIB / std::mem::size_of::<Edit>()),
            })
    }
    fn append(&mut self, bytes: &[u8]) -> Option<()> {
        if self.bytes.len() + bytes.len() > self.bytes.capacity() {
            return None;
        }
        self.bytes.extend_from_slice(bytes);
        Some(())
    }
    fn edit(&mut self, f: Feature) -> Option<()> {
        if self.edits.len() == self.edits.capacity() {
            return None;
        }
        let data = match &f {
            Feature::SoftClip(v) => v.getSequence()?,
            Feature::Insertion(v) => v.getSequence()?,
            Feature::Bases(v) => v.getBases()?,
            Feature::Scores(v) => v.getScores()?,
            _ => {
                self.edits.push(Edit::Inline(f));
                return Some(());
            }
        };
        let start = self.bytes.len() as u32;
        self.append(data)?;
        self.edits.push(Edit::Array {
            op: f.getOperator(),
            pos: f.getPosition(),
            start,
            end: self.bytes.len() as u32,
        });
        Some(())
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn finish(
        self,
        slice: &Slice,
        region: &mut CRAMReferenceRegion<'_>,
        header: &Arc<SAMFileHeader>,
        policy: ValidationStringency,
    ) -> io::Result<Ready> {
        slice.prepare_reference(&slice.getCompressionHeader(), region, warn)?;
        let restored = self.unpack(slice, region)?;
        // The reference, mate and group are the only fallible lookups in
        // conversion. Check them in record order after *all* restorations,
        // even if the caller will stop after one record.
        for fixed in &self.fixed {
            for index in [fixed.reference, fixed.mate] {
                SAMRecord::sharedReferenceName(index, Some(header)).map_err(invalid)?;
            }
            fixed.group(header).map_err(invalid)?;
        }
        Ok(Ready {
            batch: self,
            restored: restored.into_iter(),
            policy,
        })
    }

    // Equivalence: EQH-CRAM-AHEAD
    fn unpack(
        &self,
        slice: &Slice,
        region: &mut CRAMReferenceRegion<'_>,
    ) -> io::Result<Vec<Option<DecodeResult>>> {
        let multi = slice
            .getAlignmentContext()
            .getReferenceContext()
            .isMultiRef();
        let compression = slice.getCompressionHeader();
        let matrix = compression
            .getSubstitutionMatrix()
            .expect("required in the compression header");
        let mut features = Vec::new();
        let mut restored = Vec::with_capacity(self.fixed.len());
        for fixed in &self.fixed {
            features.clear();
            for edit in &self.edits[fixed.edits as usize..fixed.end as usize] {
                features.push(match edit {
                    Edit::Inline(f) => f.clone(),
                    Edit::Array {
                        op,
                        pos,
                        start,
                        end,
                    } => {
                        let data = self.bytes[*start as usize..*end as usize].to_vec();
                        match *op {
                            SoftClip::operator => SoftClip::new(*pos, data).into(),
                            Insertion::operator => Insertion::new(*pos, data).into(),
                            Bases::operator => Bases::new(*pos, data).into(),
                            Scores::operator => Scores::new(*pos, data).into(),
                            _ => unreachable!("only array features carry bytes"),
                        }
                    }
                });
            }
            let decoded = if fixed.unmapped {
                None
            } else {
                if multi && compression.isReferenceRequired() && !fixed.unknown {
                    Slice::fetch_record(
                        region,
                        fixed.reference,
                        fixed.start,
                        fixed.alignment_end,
                        warn,
                    )?;
                }
                Some(
                    Features::restoreBasesAndTags(
                        Some(&features),
                        fixed.unknown,
                        fixed.start,
                        fixed.length,
                        region,
                        matrix,
                        (!fixed.stored_md || !fixed.stored_nm)
                            && region.getCurrentReferenceBases().is_some(),
                    )
                    .map_err(invalid)?,
                )
            };
            restored.push(decoded);
        }
        Ok(restored)
    }
}

/// A normalized slice, with the validation policy from the time it was read.
/// The header used for the checks stays immutable throughout delivery.
pub(crate) struct Ready {
    batch: PackedSlice,
    restored: std::vec::IntoIter<Option<DecodeResult>>,
    policy: ValidationStringency,
}
impl Ready {
    pub(crate) fn len(&self) -> usize {
        self.restored.len()
    }

    // Equivalence: EQH-CRAM-AHEAD
    pub(crate) fn next(&mut self, header: &Arc<SAMFileHeader>) -> io::Result<Option<SAMRecord>> {
        let index = self.batch.fixed.len() - self.restored.len();
        self.restored
            .next()
            .map(|decoded| {
                self.batch.fixed[index].convert(&self.batch.bytes, header, self.policy, decoded)
            })
            .transpose()
    }

    pub(crate) fn recycle(mut self) {
        self.batch.fixed.clear();
        self.batch.bytes.clear();
        self.batch.edits.clear();
        *SPARE.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.batch);
    }
}

fn warn(class: &str, message: &str) {
    Log::getInstance(class).warn([message])
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error)
}

impl Fixed {
    fn group<'a>(&self, header: &'a SAMFileHeader) -> io::Result<Option<&'a str>> {
        let group = if self.group == Record::NO_READGROUP_ID {
            None
        } else {
            let groups = header.getReadGroups();
            groups
                .get(self.group as usize)
                .ok_or_else(|| {
                    let (group, length) = (self.group, groups.len());
                    let text = format!("Index {group} out of bounds for length {length}");
                    thrown::list_index(io::ErrorKind::InvalidData, text)
                })?
                .getId()
        };
        Ok(group)
    }

    // Equivalence: EQH-CRAM-AHEAD
    fn convert(
        &self,
        bytes: &[u8],
        header: &Arc<SAMFileHeader>,
        policy: ValidationStringency,
        decoded: Option<DecodeResult>,
    ) -> io::Result<SAMRecord> {
        let body = self.body as usize;
        let name_end = body + self.name as usize;
        let mut r = SAMRecord::from_indices(Some(header.clone()), self.reference, self.mate)
            .map_err(invalid)?;
        r.setValidationStringency(policy);
        r.setReadName(std::str::from_utf8(&bytes[body..name_end]).expect("decoded name"));
        if self.reference != SAMRecord::NO_ALIGNMENT_REFERENCE_INDEX {
            r.setAlignmentStart(self.start);
            r.setMappingQuality(self.mapq);
        }
        r.setMateAlignmentStart(self.mate_start);
        r.setFlags(self.flags);
        r.setInferredInsertSize(self.insert);
        let bases_start = name_end + self.qualities as usize;
        let (bases, md, nm) = if let Some(decoded) = decoded {
            r.setCigar(decoded.cigar);
            (
                decoded.readBases,
                if self.stored_md {
                    None
                } else {
                    decoded.mdString
                },
                if self.stored_nm { -1 } else { decoded.nmCount },
            )
        } else {
            r.setCigarString(SAMRecord::NO_ALIGNMENT_CIGAR);
            let len = if self.unknown {
                0
            } else {
                self.length as usize
            };
            (bytes[bases_start..bases_start + len].to_vec(), None, -1)
        };
        r.setSharedBuffers(
            RecordBytes::new(bases),
            RecordBytes::new(bytes[name_end..bases_start].to_vec()),
        );
        let group = self.group(header)?;
        let fields = &bytes[self.tags as usize..body];
        if fields.is_empty() && md.is_none() && nm < 0 && group.is_none() {
            return Ok(r);
        }
        let mut tags = Vec::with_capacity(fields.len() + 32 + group.map_or(0, str::len));
        tags.extend_from_slice(fields);
        let md = md.as_deref();
        if append_text(&mut tags, b"MD", md)
            && (nm < 0
                || binary_tag_codec::encode(
                    SAMTag::NM.getBinaryTag(),
                    &Value::Integer(nm),
                    &mut tags,
                )
                .is_some())
            && append_text(&mut tags, b"RG", group)
            && r.set_cram_tags(tags)
        {
            return Ok(r);
        }
        // A reference or group name may yield text outside the packed subset.
        // A float, array, hex value or a field beyond the index's u16
        // offsets needs the ordinary list for this record alone. Use the
        // values, not BAM's unsigned-array flags, as in toSAMRecord.
        if !r.set_cram_tags(fields.to_vec()) {
            let head = BinaryTagCodec::readTags(fields, 0, fields.len() as i32, policy)
                .map_err(invalid)?;
            if let Some(head) = head {
                for field in head.iter() {
                    r.setAttribute(field.tag(), field.value().clone())
                        .map_err(invalid)?;
                }
            }
        }
        if let Some(md) = md {
            r.setAttribute(SAMTag::MD, Value::from(md))
                .map_err(invalid)?;
        }
        if nm >= 0 {
            r.setAttribute(SAMTag::NM, Value::Integer(nm))
                .map_err(invalid)?;
        }
        r.setAttribute(SAMTag::RG, group.map(Value::from))
            .map_err(invalid)?;
        Ok(r)
    }
}

fn append_text(out: &mut Vec<u8>, key: &[u8; 2], value: Option<&str>) -> bool {
    if let Some(text) = value {
        if !text.is_ascii() || text.as_bytes().contains(&0) {
            return false;
        }
        out.extend_from_slice(key);
        out.push(b'Z');
        out.extend_from_slice(text.as_bytes());
        out.push(0);
    }
    true
}
