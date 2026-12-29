//! Containers of CRAM files that are decoded again: EQH-CRAM-RECORDS.
use super::encoded_records::{fields, output};
use crate::htsjdk::samtools::cram::build::{CRAMReferenceRegion, CramContainerIterator};
use crate::htsjdk::samtools::cram::r#ref::CRAMReferenceSource;
use crate::htsjdk::samtools::cram::structure::CRAMCompressionProfile::{FAST, NORMAL};
use crate::htsjdk::samtools::cram::structure::{CRAMEncodingStrategy, CompressorCache};
use crate::htsjdk::samtools::util::SequenceUtil;
use crate::htsjdk::samtools::ValidationStringency::{SILENT, STRICT};
use crate::htsjdk::samtools::{
    CRAMFileWriter, CRAMIterator, SAMFileHeader, SAMFileWriter, SAMRecord, SAMSequenceRecord,
    SAMTagValue, SamPairUtil, SamReaderError, SortOrder,
};
use crate::testing::{rounds, Random};
use std::cell::Cell;
use std::sync::Arc;

const CONTIGS: [(&str, usize); 2] = [("c0", 300), ("c1", 90)];

/// A source that can fail once
pub(super) struct Source {
    contigs: [Vec<u8>; 2],
    /// The number of the call that fails, counted from now
    fail_at: Cell<Option<usize>>,
    failures: Cell<usize>,
}
impl Source {
    pub(super) fn new(random: &mut Random) -> Self {
        Self {
            contigs: CONTIGS
                .map(|(_, length)| (0..length).map(|_| random.pick(b"ACGTN")).collect()),
            fail_at: Cell::new(None),
            failures: Cell::new(0),
        }
    }
    fn call(&self, sequence: &SAMSequenceRecord) -> Result<&[u8], String> {
        let left = self.fail_at.get();
        self.fail_at.set(left.and_then(|n| n.checked_sub(1)));
        if left == Some(0) {
            self.failures.set(self.failures.get() + 1);
            return Err("the source failed once".into());
        }
        let name = sequence.getSequenceName();
        let index = CONTIGS.iter().position(|contig| Some(contig.0) == name);
        Ok(&self.contigs[index.unwrap()])
    }
}
impl CRAMReferenceSource for &Source {
    fn getReferenceBases(
        &mut self,
        sequence: &SAMSequenceRecord,
        _: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        self.call(sequence).map(|bases| Some(bases.to_vec()))
    }
    fn getReferenceBasesByRegion(
        &mut self,
        sequence: &SAMSequenceRecord,
        start: i32,
        length: i32,
    ) -> Result<Option<Vec<u8>>, String> {
        let bases = self.call(sequence)?;
        let start = bases.len().min(start as usize);
        let end = bases.len().min(start + length as usize);
        Ok(Some(bases[start..end].to_vec()))
    }
}

impl Random {
    /// A valid record. `contig` 2 stands for no place. Places on both contigs are the `same`, or
    /// never.
    pub(super) fn placed(
        &mut self,
        header: &Arc<SAMFileHeader>,
        source: &Source,
        contig: usize,
        i: usize,
        same: bool,
    ) -> SAMRecord {
        let mut record = SAMRecord::new(Some(Arc::clone(header)));
        record.setReadName(format!("r{i}").as_str());
        let length = if same { 30 } else { 20 + self.below(20) };
        let mut bases: Vec<u8> = (0..length).map(|_| self.pick(b"ACGTN")).collect();
        if contig < 2 {
            let start = match same {
                true => self.pick(&[4, 20]),
                false => self.below((CONTIGS[contig].1 - 50) / 2) * 2 + contig,
            };
            let (cigar, gap) = match self.below(if same { 1 } else { 4 }) {
                0 if same => (format!("{length}M"), 0),
                0 => (format!("5S{}M", length - 5), 0),
                1 => (format!("10M3D{}M", length - 10), 3),
                2 => (format!("10M4I{}M", length - 14), 0),
                _ => (format!("{length}M"), 0),
            };
            if !cigar.contains(['S', 'I']) {
                let reference = &source.contigs[contig][start..];
                bases[..10].copy_from_slice(&reference[..10]);
                bases[10..].copy_from_slice(&reference[10 + gap..length + gap]);
                let place = self.below(length);
                bases[place] = self.pick(b"ACGTN");
            }
            record.setReferenceIndex(contig as i32).unwrap();
            record.setAlignmentStart(start as i32 + 1);
            record.setCigarString(cigar.as_str());
            record.setMappingQuality(30);
            record.setFlags(self.pick(&[0, 16, 1024]));
        } else {
            record.setFlags(4);
        }
        let qualities = bases.iter().map(|_| self.below(40) as u8).collect();
        record.setReadBases(bases);
        record.setBaseQualities(Some(qualities));
        if self.one_in(2) {
            let text = SAMTagValue::from(format!("text {}", self.below(9)));
            record.setAttribute("XS", text).unwrap();
        }
        if self.one_in(2) {
            let number = SAMTagValue::Integer(self.pick(&[0, -1, 255, 70_000]));
            record.setAttribute("XI", number).unwrap();
        }
        record
    }

    /// Records in the order of a sorted file, some of them pairs
    fn sorted(
        &mut self,
        header: &Arc<SAMFileHeader>,
        source: &Source,
        same: bool,
    ) -> Vec<SAMRecord> {
        let mut records = Vec::new();
        for i in 0..1 + self.below(20) {
            let contig = self.pick(&[0, 0, 1, 1, 2]);
            let mut first = self.placed(header, source, contig, i, same);
            if contig < 2 && self.one_in(3) {
                let mut second = self.placed(header, source, contig, i, same);
                first.setFlags(1 | 64);
                second.setFlags(1 | 128 | 16);
                SamPairUtil::setMateInfo(&mut first, &mut second).unwrap();
                records.push(second);
            }
            records.push(first);
        }
        records.sort_by_key(|r| {
            let contig = r.getReferenceIndex().unwrap();
            (contig as u32, r.getAlignmentStart())
        });
        records
    }
}

pub(super) fn header() -> Arc<SAMFileHeader> {
    let mut header = SAMFileHeader::new();
    for (name, length) in CONTIGS {
        let sequence = SAMSequenceRecord::new(name, length as i32).unwrap();
        header.addSequence(sequence).unwrap();
    }
    header.setSortOrder(SortOrder::coordinate);
    Arc::new(header)
}

fn write(
    records: &[SAMRecord],
    header: &Arc<SAMFileHeader>,
    mut source: &Source,
    strategy: CRAMEncodingStrategy,
) -> Vec<u8> {
    let mut file = Vec::new();
    let mut writer = CRAMFileWriter::withEncodingStrategy(
        strategy,
        &mut file,
        None,
        true,
        &mut source,
        header,
        None,
    )
    .unwrap();
    for record in records {
        writer.addAlignment(record.clone()).unwrap();
    }
    writer.close().unwrap();
    drop(writer);
    file
}

fn tell(record: &SAMRecord) -> (String, Result<Vec<u8>, String>) {
    (fields(record), output(record))
}

/// What can be seen in the file as in the record that was written
fn sight(record: &SAMRecord) -> String {
    let place = (record.getReferenceName(), record.getAlignmentStart());
    let bases = (record.getCigarString(), record.getReadString());
    let mate = record.getMateAlignmentStart();
    let (name, flags) = (record.getReadName(), record.getFlags());
    format!("{name:?} {flags} {place:?} {bases:?} {mate}")
}

/// `CRAMIterator` of HTSJDK, whose containers keep all of their records
struct Model {
    containers: Vec<Vec<Row>>,
    /// The number of containers that were decoded. The last of them is the current one.
    decoded: usize,
    cursor: usize,
}
struct Row {
    contig: i32,
    start: i32,
    text: (String, Result<Vec<u8>, String>),
    /// The mapping quality that was set in the record of the container
    edited: Option<i32>,
    taken: bool,
}
impl Model {
    fn restart(&mut self) {
        (self.decoded, self.cursor) = (0, 0);
        for row in self.containers.iter_mut().flatten() {
            (row.taken, row.edited) = (false, None);
        }
    }
    fn rows(&mut self) -> &mut [Row] {
        match self.decoded {
            0 => &mut [],
            n => &mut self.containers[n - 1],
        }
    }
    /// Whether the next call decodes a container
    fn needs_container(&mut self) -> bool {
        self.cursor >= self.rows().len() && self.decoded < self.containers.len()
    }
    /// `hasNext`: false at the end
    fn fill(&mut self) -> bool {
        if self.needs_container() {
            (self.decoded, self.cursor) = (self.decoded + 1, 0);
        }
        self.cursor < self.rows().len()
    }
    /// The next container could not be decoded. Its records are never seen.
    fn skip(&mut self) {
        assert!(self.fill());
        self.cursor = self.rows().len();
    }
    /// `advanceToAlignmentInContainer`, whose place counts the records of the contig only
    fn advance(&mut self, contig: i32, position: i32) -> bool {
        if !self.fill() {
            return false;
        }
        let rows = self.rows();
        let found = rows
            .iter()
            .filter(|row| contig == -1 || row.contig == contig)
            .position(|row| match position {
                ..=0 => row.start == 0,
                _ => row.start >= position,
            });
        let end = rows.len();
        self.cursor = found.unwrap_or(end);
        found.is_some()
    }
}

#[test]
fn a_container_is_decoded_again_like_at_first() {
    let mut random = Random::new(1);
    // Second decodings, failed ones, steps back to a record that was taken, places that are
    // not those of the records found, edits that were seen again, failed first decodings
    let mut seen = [0; 6];
    for round in 0..rounds(16) {
        let source = Source::new(&mut random);
        let header = header();
        let same = round % 2 == 1;
        let written = random.sorted(&header, &source, same);

        // The codecs of NORMAL are slow in a test, but the iterator keeps them between containers.
        let profile = if round % 24 == 0 { NORMAL } else { FAST };
        let mut strategy = profile.toStrategy();
        // Contigs share a container if one of them has fewer records than the minimum.
        let minimum = if same {
            30
        } else {
            random.pick(&[1, 2, 4, 30])
        };
        strategy
            .setMinimumSingleReferenceSliceSize(minimum)
            .unwrap();
        strategy
            .setReadsPerSlice(minimum + random.below(6) as i32)
            .unwrap();
        strategy
            .setSlicesPerContainer(1 + random.below(3) as i32)
            .unwrap();
        let file = write(&written, &header, &source, strategy);

        // A reader that takes no record twice
        let mut given = &source;
        let mut fresh = CRAMIterator::fromReader(&file[..], &mut given, SILENT).unwrap();
        let mut containers = CramContainerIterator::new(&file[..]).unwrap();
        let mut model = Model {
            containers: Vec::new(),
            decoded: 0,
            cursor: 0,
        };
        let mut expected = written.iter();
        while containers.hasNext().unwrap() {
            let container = containers.nextContainer().unwrap();
            if container.isEOF() {
                break;
            }
            let count = container.getContainerHeader().getNumberOfRecords();
            let rows = (0..count).map(|_| {
                let record = fresh.nextRecord().unwrap().unwrap();
                assert_eq!(sight(&record), sight(expected.next().unwrap()));
                Row {
                    contig: record.getReferenceIndex().unwrap(),
                    start: record.getAlignmentStart(),
                    text: tell(&record),
                    edited: None,
                    taken: false,
                }
            });
            model.containers.push(rows.collect());
        }
        assert!(expected.next().is_none() && fresh.nextRecord().unwrap().is_none());

        for _ in 0..4 {
            model.restart();
            let policy = random.pick(&[SILENT, STRICT]);
            let mut given = &source;
            let mut iterator = CRAMIterator::fromReader(&file[..], &mut given, policy).unwrap();
            for _ in 0..200 {
                let first = model.needs_container();
                let failures = source.failures.get();
                // At the same places on another contig HTSJDK takes the bases that are left from
                // the container before the failed one.
                if first && !same && random.one_in(6) {
                    source.fail_at.set(Some(random.below(2)));
                }
                let failed = |error: Option<&SamReaderError>| {
                    source.fail_at.set(None);
                    let failed = source.failures.get() > failures;
                    if failed {
                        let error = error.expect("a failure of the source").to_string();
                        assert!(error.contains("the source failed once"), "{error}");
                    }
                    failed
                };
                if random.one_in(2) {
                    let (contig, position) = match model.rows() {
                        rows if !rows.is_empty() && !random.one_in(4) => {
                            let row = &rows[random.below(rows.len())];
                            (row.contig, row.start - random.below(3) as i32)
                        }
                        _ => (random.pick(&[-1, 0, 1]), random.pick(&[0, 1, 60, 1_000])),
                    };
                    let missing = !first && model.fill() && model.rows().iter().any(|r| r.taken);
                    if !first && random.one_in(3) {
                        source.fail_at.set(Some(random.below(3)));
                    }
                    let advanced = iterator.advanceToAlignmentInContainer(contig, position);
                    let advanced = match advanced {
                        Err(error) if failed(Some(&error)) => {
                            assert!(first || missing, "the container was complete");
                            // Without a first decoding everything is as before the call.
                            if first {
                                model.skip();
                            }
                            seen[if first { 5 } else { 1 }] += 1;
                            continue;
                        }
                        advanced => advanced.unwrap(),
                    };
                    assert!(!failed(None));
                    let before = model.cursor;
                    assert_eq!(advanced, model.advance(contig, position));
                    if missing {
                        seen[0] += 1;
                        let cursor = model.cursor;
                        let rows = model.rows();
                        seen[2] += usize::from(cursor < before && rows[cursor].taken);
                        if let Some(row) = rows.get(cursor) {
                            seen[3] += usize::from(contig != -1 && row.contig != contig);
                        }
                        for row in rows.iter_mut().filter(|row| row.taken) {
                            // A record that was given away takes its edits along.
                            (row.taken, row.edited) = (false, None);
                        }
                    }
                    continue;
                }
                let keep = random.one_in(3);
                let mut taken = None;
                let record = if keep {
                    iterator.nextRecordMut()
                } else {
                    iterator.nextRecord().map(|record| {
                        taken = record;
                        taken.as_mut()
                    })
                };
                let record = match record {
                    Err(error) if failed(Some(&error)) => {
                        model.skip();
                        seen[5] += 1;
                        continue;
                    }
                    record => record.unwrap(),
                };
                assert!(!failed(None));
                let row = model.fill().then(|| {
                    model.cursor += 1;
                    let place = model.cursor - 1;
                    &mut model.rows()[place]
                });
                assert_eq!(record.is_some(), row.is_some());
                let (Some(record), Some(row)) = (record, row) else {
                    break;
                };
                let mut plain = record.clone();
                if let Some(quality) = row.edited {
                    seen[4] += 1;
                    assert_eq!(record.getMappingQuality(), quality);
                    plain.setMappingQuality(30);
                }
                assert_eq!(tell(&plain), row.text);
                row.taken |= !keep;
                if keep && row.contig >= 0 && random.one_in(2) {
                    row.edited = Some(random.below(60) as i32);
                    record.setMappingQuality(row.edited.unwrap());
                }
            }
        }
    }
    assert!(seen.iter().all(|&n| n > 4), "{seen:?}");
}

/// Both records have the same place on their contigs. When the source fails, the bases of the
/// second contig are the last ones that were read.
#[test]
fn a_failed_second_decoding_leaves_no_bases_of_another_contig() {
    let mut random = Random::new(1);
    let source = Source::new(&mut random);
    let header = header();
    let written = [0, 1].map(|contig| {
        let mut record = random.placed(&header, &source, contig, contig, true);
        record.setAlignmentStart(5);
        record.setReadBases(source.contigs[contig][4..34].to_vec());
        record
    });
    let file = write(&written, &header, &source, FAST.toStrategy());
    let mut given = &source;
    let mut iterator = CRAMIterator::fromReader(&file[..], &mut given, SILENT).unwrap();
    let first = iterator.nextRecord().unwrap().unwrap();
    source.fail_at.set(Some(0));
    assert!(iterator.advanceToAlignmentInContainer(0, 5).is_err());
    assert!(iterator.advanceToAlignmentInContainer(0, 5).unwrap());
    let again = iterator.nextRecord().unwrap().unwrap();
    assert_eq!(sight(&first), sight(&written[0]));
    assert_eq!(tell(&again), tell(&first));
}

/// If a region cannot be read, HTSJDK keeps the bases of the one before it under the number of
/// the new contig. The next container finds them if it begins with the same place there.
#[test]
fn the_container_after_a_failed_one_has_the_bases_of_java() {
    let mut random = Random::new(2);
    let source = Source::new(&mut random);
    let header = header();
    // Three containers. Only the last one has several contigs, so that no MD5 is checked.
    let written = [0, 0, 1, 1, 1, 2].map(|contig| {
        let mut record = random.placed(&header, &source, contig, contig, true);
        if contig < 2 {
            record.setAlignmentStart(5);
            record.setReadBases(source.contigs[contig][4..34].to_vec());
        }
        record
    });
    let mut strategy = FAST.toStrategy();
    strategy.setMinimumSingleReferenceSliceSize(2).unwrap();
    strategy.setReadsPerSlice(2).unwrap();
    let file = write(&written, &header, &source, strategy);
    let mut given = &source;
    let mut iterator = CRAMIterator::fromReader(&file[..], &mut given, SILENT).unwrap();
    for record in &written[..2] {
        let read = iterator.nextRecord().unwrap().unwrap();
        assert_eq!(sight(&read), sight(record));
    }
    source.fail_at.set(Some(0));
    assert!(iterator.nextRecord().is_err());
    let read = iterator.nextRecord().unwrap().unwrap();
    assert_eq!(read.getReferenceName(), written[4].getReferenceName());
    assert_eq!(read.getReadString(), written[0].getReadString());
    let read = iterator.nextRecord().unwrap().unwrap();
    assert_eq!(sight(&read), sight(&written[5]));
    assert!(iterator.nextRecord().unwrap().is_none());
}

/// The alignment that a normalized record lends to a counter of mismatches is that of the record
/// which HTSJDK makes of it.
#[test]
fn an_alignment_for_mismatches_is_that_of_the_record() {
    let mut random = Random::new(6);
    let (mut lent, mut kept) = (0, 0);
    for _ in 0..rounds(8) {
        let source = Source::new(&mut random);
        let header = header();
        let written = random.sorted(&header, &source, false);
        let file = write(&written, &header, &source, FAST.toStrategy());
        let mut given = &source;
        let mut region = CRAMReferenceRegion::new(&mut given, header.getSequenceDictionary());
        let mut cache = CompressorCache::new();
        for container in CramContainerIterator::new(&file[..]).unwrap() {
            for slice in container.unwrap().getSlices() {
                let mut records = slice.deserializeCRAMRecords(&mut cache, SILENT).unwrap();
                assert!(records
                    .iter()
                    .all(|r| r.tryAlignmentForMismatchCount(&header).is_none()));
                slice
                    .normalizeCRAMRecords(&mut records, &mut region)
                    .unwrap();
                for record in records {
                    let expected = record.toSAMRecord(header.clone()).unwrap();
                    let Some((bases, cigar, start)) = record.tryAlignmentForMismatchCount(&header)
                    else {
                        kept += 1;
                        continue;
                    };
                    lent += 1;
                    assert_eq!(bases, expected.tryGetReadBases().unwrap().unwrap());
                    assert_eq!(cigar, expected.getCigar().unwrap());
                    assert_eq!(start, expected.getAlignmentStart());
                    let index = expected.getReferenceIndex().unwrap() as usize;
                    let reference = &source.contigs[index];
                    assert_eq!(
                        SequenceUtil::tryCountMismatchesFromCigar(bases, cigar, start, reference),
                        SequenceUtil::countMismatches(&expected, reference).ok()
                    );
                }
            }
        }
    }
    assert!(lent > 20 && kept > 0, "{lent} {kept}");
}
